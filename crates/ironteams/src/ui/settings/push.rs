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
        text_nav_row: px(s, "text-nav-row"),
        text_nav_row_hint: px(s, "text-nav-row-hint"),
        text_nav_header: px(s, "text-nav-header"),
        text_app_card_title: px(s, "text-app-card-title"),
        text_app_card_developer: px(s, "text-app-card-developer"),
        text_app_card_blurb: px(s, "text-app-card-blurb"),
        text_app_card_meta: px(s, "text-app-card-meta"),
        text_background_tile_name: px(s, "text-background-tile-name"),
        text_background_tile_tip: px(s, "text-background-tile-tip"),
        text_file_card_kind: px(s, "text-file-card-kind"),
        text_attach_title: px(s, "text-attach-title"),
        text_attach_note: px(s, "text-attach-note"),
        text_loop_card_icon: px(s, "text-loop-card-icon"),
        text_loop_card_action: px(s, "text-loop-card-action"),
        text_loop_card_browser: px(s, "text-loop-card-browser"),
        text_meet_card_join: px(s, "text-meet-card-join"),
        text_card_fact_label: px(s, "text-card-fact-label"),
        text_card_input_label: px(s, "text-card-input-label"),
        text_card_choice: px(s, "text-card-choice"),
        text_code_block: px(s, "text-code-block"),
        text_code_copied: px(s, "text-code-copied"),
        text_day_cell: px(s, "text-day-cell"),
        text_time_option: px(s, "text-time-option"),
        text_date_time_label: px(s, "text-date-time-label"),
        text_date_time_value: px(s, "text-date-time-value"),
        text_date_month: px(s, "text-date-month"),
        text_date_weekday: px(s, "text-date-weekday"),
        text_date_time_error: px(s, "text-date-time-error"),
        text_delivery_tip: px(s, "text-delivery-tip"),
        text_dial_key: px(s, "text-dial-key"),
        text_dial_key_letters: px(s, "text-dial-key-letters"),
        text_drop_zone: px(s, "text-drop-zone"),
        text_emoji_cell: px(s, "text-emoji-cell"),
        text_empty_state_title: px(s, "text-empty-state-title"),
        text_empty_state_title_compact: px(s, "text-empty-state-title-compact"),
        text_empty_state_help: px(s, "text-empty-state-help"),
        text_empty_state_help_compact: px(s, "text-empty-state-help-compact"),
        text_page_empty_title: px(s, "text-page-empty-title"),
        text_page_empty_help: px(s, "text-page-empty-help"),
        text_gif_tab: px(s, "text-gif-tab"),
        text_gif_search: px(s, "text-gif-search"),
        text_gif_status: px(s, "text-gif-status"),
        text_gif_cell_title: px(s, "text-gif-cell-title"),
        text_gif_credit: px(s, "text-gif-credit"),
        text_fixed_line_editor: px(s, "text-fixed-line-editor"),
        text_loop_header: px(s, "text-loop-header"),
        text_loop_bullet: px(s, "text-loop-bullet"),
        text_loop_add: px(s, "text-loop-add"),
        text_loop_note: px(s, "text-loop-note"),
        text_mention_input: px(s, "text-mention-input"),
        text_mention_name: px(s, "text-mention-name"),
        text_mention_detail: px(s, "text-mention-detail"),
        text_mention_searching: px(s, "text-mention-searching"),
        text_oof_notice_title: px(s, "text-oof-notice-title"),
        text_oof_notice_note: px(s, "text-oof-notice-note"),
        text_person_chip: px(s, "text-person-chip"),
        text_person_chip_remove: px(s, "text-person-chip-remove"),
        text_person_name: px(s, "text-person-name"),
        text_person_detail: px(s, "text-person-detail"),
        text_person_picker_label: px(s, "text-person-picker-label"),
        text_person_picker_input: px(s, "text-person-picker-input"),
        text_person_picker_note: px(s, "text-person-picker-note"),
        text_person_picker_error: px(s, "text-person-picker-error"),
        text_pinned_sender: px(s, "text-pinned-sender"),
        text_pinned_preview: px(s, "text-pinned-preview"),
        text_pinned_counter: px(s, "text-pinned-counter"),
        text_reaction_search: px(s, "text-reaction-search"),
        text_reaction_cell: px(s, "text-reaction-cell"),
        text_reaction_empty: px(s, "text-reaction-empty"),
        text_save_format_title: px(s, "text-save-format-title"),
        text_save_format_file: px(s, "text-save-format-file"),
        text_seen_by_title: px(s, "text-seen-by-title"),
        text_seen_by_name: px(s, "text-seen-by-name"),
        text_select_bar: px(s, "text-select-bar"),
        text_select_bar_button: px(s, "text-select-bar-button"),
        text_snippet_name: px(s, "text-snippet-name"),
        text_snippet_preview: px(s, "text-snippet-preview"),
        text_spell_empty: px(s, "text-spell-empty"),
        text_choice_pill: px(s, "text-choice-pill"),
        text_voice_clock: px(s, "text-voice-clock"),
        text_voice_speed: px(s, "text-voice-speed"),
        text_reply_bar_author: px(s, "text-reply-bar-author"),
        text_reply_bar_preview: px(s, "text-reply-bar-preview"),
        text_composer_subject: px(s, "text-composer-subject"),
        text_composer_input: px(s, "text-composer-input"),
        text_pending_chip_name: px(s, "text-pending-chip-name"),
        text_pending_chip_detail: px(s, "text-pending-chip-detail"),
        text_importance_tag: px(s, "text-importance-tag"),
        text_importance_remove: px(s, "text-importance-remove"),
        text_dictation_status: px(s, "text-dictation-status"),
        text_dictation_clock: px(s, "text-dictation-clock"),
        text_dictation_preview: px(s, "text-dictation-preview"),
        text_dictation_uncertain: px(s, "text-dictation-uncertain"),
        text_voice_recorder_status: px(s, "text-voice-recorder-status"),
        text_voice_recorder_clock: px(s, "text-voice-recorder-clock"),
        text_voice_recorder_position: px(s, "text-voice-recorder-position"),
        text_apps_row_letter: px(s, "text-apps-row-letter"),
        text_apps_row_title: px(s, "text-apps-row-title"),
        text_apps_row_detail: px(s, "text-apps-row-detail"),
        text_apps_row_hint: px(s, "text-apps-row-hint"),
        text_apps_title: px(s, "text-apps-title"),
        text_apps_status: px(s, "text-apps-status"),
        text_apps_label: px(s, "text-apps-label"),
        text_apps_heading: px(s, "text-apps-heading"),
        text_apps_note: px(s, "text-apps-note"),
        text_apps_card_name: px(s, "text-apps-card-name"),
        text_format_button: px(s, "text-format-button"),
        text_stepper_label: px(s, "text-stepper-label"),
        text_stepper_value: px(s, "text-stepper-value"),
        text_format_toggle: px(s, "text-format-toggle"),
        text_format_preview_title: px(s, "text-format-preview-title"),
        text_format_popup_label: px(s, "text-format-popup-label"),
        text_format_insert: px(s, "text-format-insert"),
        text_format_link_input: px(s, "text-format-link-input"),
        text_format_link_hint: px(s, "text-format-link-hint"),
        text_emoji_suggestion_glyph: px(s, "text-emoji-suggestion-glyph"),
        text_emoji_suggestion_name: px(s, "text-emoji-suggestion-name"),
        text_emoji_search: px(s, "text-emoji-search"),
        text_emoji_tab: px(s, "text-emoji-tab"),
        text_emoji_recent: px(s, "text-emoji-recent"),
        text_emoji_skin_label: px(s, "text-emoji-skin-label"),
        text_emoji_skin: px(s, "text-emoji-skin"),
        text_composer_menu_title: px(s, "text-composer-menu-title"),
        text_composer_menu_row: px(s, "text-composer-menu-row"),
        text_send_option: px(s, "text-send-option"),
        text_send_option_detail: px(s, "text-send-option-detail"),
        text_quick_chip: px(s, "text-quick-chip"),
        text_unit_step: px(s, "text-unit-step"),
        text_schedule_title: px(s, "text-schedule-title"),
        text_schedule_field: px(s, "text-schedule-field"),
        text_schedule_error: px(s, "text-schedule-error"),
        text_schedule_hint: px(s, "text-schedule-hint"),
        text_schedule_button: px(s, "text-schedule-button"),
        text_schedule_month: px(s, "text-schedule-month"),
        text_schedule_weekday: px(s, "text-schedule-weekday"),
        text_schedule_day_number: px(s, "text-schedule-day-number"),
        text_schedule_note: px(s, "text-schedule-note"),
        text_schedule_banner: px(s, "text-schedule-banner"),
        text_scheduled_label: px(s, "text-scheduled-label"),
        text_scheduled_text: px(s, "text-scheduled-text"),
        text_remove_history: px(s, "text-remove-history"),
        text_find_input: px(s, "text-find-input"),
        text_find_count: px(s, "text-find-count"),
        text_header_tab: px(s, "text-header-tab"),
        text_rename_input: px(s, "text-rename-input"),
        text_people_count: px(s, "text-people-count"),
        text_chat_column_title: px(s, "text-chat-column-title"),
        text_chat_column_title_closable: px(s, "text-chat-column-title-closable"),
        text_jump_pill: px(s, "text-jump-pill"),
        text_chat_unavailable: px(s, "text-chat-unavailable"),
        text_history_pill: px(s, "text-history-pill"),
        text_history_pill_action: px(s, "text-history-pill-action"),
        text_chat_empty: px(s, "text-chat-empty"),
        text_post_sender: px(s, "text-post-sender"),
        text_post_time: px(s, "text-post-time"),
        text_post_edited: px(s, "text-post-edited"),
        text_image_overflow: px(s, "text-image-overflow"),
        text_post_item: px(s, "text-post-item"),
        text_day_line: px(s, "text-day-line"),
        text_new_line: px(s, "text-new-line"),
        text_system_line: px(s, "text-system-line"),
        text_flat_time_tight: px(s, "text-flat-time-tight"),
        text_flat_time: px(s, "text-flat-time"),
        text_bubble_sender: px(s, "text-bubble-sender"),
        text_bubble_time: px(s, "text-bubble-time"),
        text_bubble_edited: px(s, "text-bubble-edited"),
        text_importance: px(s, "text-importance"),
        text_post_subject: px(s, "text-post-subject"),
        text_bubble_subject: px(s, "text-bubble-subject"),
        text_quote_time: px(s, "text-quote-time"),
        text_quote_author: px(s, "text-quote-author"),
        text_quote_text: px(s, "text-quote-text"),
        text_deleted: px(s, "text-deleted"),
        text_undo: px(s, "text-undo"),
        text_translate_note: px(s, "text-translate-note"),
        text_translate_link: px(s, "text-translate-link"),
        text_failed_line: px(s, "text-failed-line"),
        text_failed_action: px(s, "text-failed-action"),
        text_reply_count: px(s, "text-reply-count"),
        text_quick_reaction: px(s, "text-quick-reaction"),
        text_receipt: px(s, "text-receipt"),
        text_acked_by: px(s, "text-acked-by"),
        text_receipt_count: px(s, "text-receipt-count"),
        text_posts_link: px(s, "text-posts-link"),
        text_announcement_chip: px(s, "text-announcement-chip"),
        text_announcement_headline: px(s, "text-announcement-headline"),
        text_divider: px(s, "text-divider"),
        text_post_reply_arrow: px(s, "text-post-reply-arrow"),
        text_post_reply: px(s, "text-post-reply"),
        text_thread_title: px(s, "text-thread-title"),
        text_thread_channel: px(s, "text-thread-channel"),
        text_filter_row: px(s, "text-filter-row"),
        text_filter_chip: px(s, "text-filter-chip"),
        text_filter_chip_arrow: px(s, "text-filter-chip-arrow"),
        text_filter_chip_clear: px(s, "text-filter-chip-clear"),
        text_posts_empty: px(s, "text-posts-empty"),
        text_reactor_name: px(s, "text-reactor-name"),
        text_reaction_card_title: px(s, "text-reaction-card-title"),
        text_toast_button: px(s, "text-toast-button"),
        text_fixed_toast_reaction: px(s, "text-fixed-toast-reaction"),
        text_toast_app: px(s, "text-toast-app"),
        text_toast_title: px(s, "text-toast-title"),
        text_toast_sender: px(s, "text-toast-sender"),
        text_toast_body: px(s, "text-toast-body"),
        text_toast_reply_hint: px(s, "text-toast-reply-hint"),
        text_toast_menu: px(s, "text-toast-menu"),
        text_settings_quick_reaction: px(s, "text-settings-quick-reaction"),
        text_accounts_code: px(s, "text-accounts-code"),
        text_preview_rail_label: px(s, "text-preview-rail-label"),
        text_preview_rail_badge: px(s, "text-preview-rail-badge"),
        text_preview_avatar_initials: px(s, "text-preview-avatar-initials"),
        text_preview_chat_name: px(s, "text-preview-chat-name"),
        text_preview_chat_badge: px(s, "text-preview-chat-badge"),
        text_preview_search: px(s, "text-preview-search"),
        text_preview_list_title: px(s, "text-preview-list-title"),
        text_preview_chat_title: px(s, "text-preview-chat-title"),
        text_preview_day: px(s, "text-preview-day"),
        text_preview_bubble: px(s, "text-preview-bubble"),
        text_preview_code: px(s, "text-preview-code"),
        text_preview_box_hint: px(s, "text-preview-box-hint"),
        text_preview_send: px(s, "text-preview-send"),
        text_theme_editor_line: px(s, "text-theme-editor-line"),
        radius_nav_row: px(s, "radius-nav-row"),
        radius_nav_row_mark: px(s, "radius-nav-row-mark"),
        radius_app_card: px(s, "radius-app-card"),
        radius_background_tile: px(s, "radius-background-tile"),
        radius_background_tile_image: px(s, "radius-background-tile-image"),
        radius_background_tile_tip: px(s, "radius-background-tile-tip"),
        radius_file_card: px(s, "radius-file-card"),
        radius_file_card_kind: px(s, "radius-file-card-kind"),
        radius_file_card_menu: px(s, "radius-file-card-menu"),
        radius_attach_card: px(s, "radius-attach-card"),
        radius_attach_card_icon: px(s, "radius-attach-card-icon"),
        radius_attach_card_button: px(s, "radius-attach-card-button"),
        radius_theme_swatch: px(s, "radius-theme-swatch"),
        radius_card_view: px(s, "radius-card-view"),
        radius_code_block: px(s, "radius-code-block"),
        radius_code_button: px(s, "radius-code-button"),
        radius_time_option: px(s, "radius-time-option"),
        radius_date_time_box: px(s, "radius-date-time-box"),
        radius_date_calendar: px(s, "radius-date-calendar"),
        radius_date_times: px(s, "radius-date-times"),
        radius_delivery_tip: px(s, "radius-delivery-tip"),
        radius_dial_key: px(s, "radius-dial-key"),
        radius_drop_zone_label: px(s, "radius-drop-zone-label"),
        radius_emoji_cell: px(s, "radius-emoji-cell"),
        radius_gif_picker: px(s, "radius-gif-picker"),
        radius_gif_tab: px(s, "radius-gif-tab"),
        radius_gif_search: px(s, "radius-gif-search"),
        radius_gif_cell: px(s, "radius-gif-cell"),
        radius_level_bar: px(s, "radius-level-bar"),
        radius_line_image_frame: px(s, "radius-line-image-frame"),
        radius_line_image_remove: px(s, "radius-line-image-remove"),
        radius_loop_editor: px(s, "radius-loop-editor"),
        radius_loop_header_icon: px(s, "radius-loop-header-icon"),
        radius_mention_picker: px(s, "radius-mention-picker"),
        radius_mention_row: px(s, "radius-mention-row"),
        radius_message_table: px(s, "radius-message-table"),
        radius_person_chip: px(s, "radius-person-chip"),
        radius_person_chip_remove: px(s, "radius-person-chip-remove"),
        radius_person_row: px(s, "radius-person-row"),
        radius_person_picker_box: px(s, "radius-person-picker-box"),
        radius_person_picker_list: px(s, "radius-person-picker-list"),
        radius_reaction_picker: px(s, "radius-reaction-picker"),
        radius_reaction_search: px(s, "radius-reaction-search"),
        radius_reaction_cell: px(s, "radius-reaction-cell"),
        radius_seen_by: px(s, "radius-seen-by"),
        radius_select_bar_button: px(s, "radius-select-bar-button"),
        radius_snippet_picker: px(s, "radius-snippet-picker"),
        radius_snippet_row: px(s, "radius-snippet-row"),
        radius_spell_menu: px(s, "radius-spell-menu"),
        radius_choice_pill: px(s, "radius-choice-pill"),
        radius_voice_unplayed: px(s, "radius-voice-unplayed"),
        radius_voice_speed: px(s, "radius-voice-speed"),
        radius_voice_progress: px(s, "radius-voice-progress"),
        radius_reply_bar: px(s, "radius-reply-bar"),
        radius_composer_box: px(s, "radius-composer-box"),
        radius_pending_chip: px(s, "radius-pending-chip"),
        radius_pending_chip_preview: px(s, "radius-pending-chip-preview"),
        radius_pending_chip_remove: px(s, "radius-pending-chip-remove"),
        radius_importance_tag: px(s, "radius-importance-tag"),
        radius_importance_remove: px(s, "radius-importance-remove"),
        radius_dictation_dot: px(s, "radius-dictation-dot"),
        radius_dictation_level: px(s, "radius-dictation-level"),
        radius_dictation: px(s, "radius-dictation"),
        radius_voice_recorder_dot: px(s, "radius-voice-recorder-dot"),
        radius_voice_recorder_send: px(s, "radius-voice-recorder-send"),
        radius_voice_recorder: px(s, "radius-voice-recorder"),
        radius_apps_row: px(s, "radius-apps-row"),
        radius_apps_row_tile: px(s, "radius-apps-row-tile"),
        radius_apps_panel: px(s, "radius-apps-panel"),
        radius_format_button: px(s, "radius-format-button"),
        radius_format_swatch: px(s, "radius-format-swatch"),
        radius_stepper_button: px(s, "radius-stepper-button"),
        radius_format_toggle: px(s, "radius-format-toggle"),
        radius_format_preview: px(s, "radius-format-preview"),
        radius_format_popup: px(s, "radius-format-popup"),
        radius_format_insert: px(s, "radius-format-insert"),
        radius_format_link_input: px(s, "radius-format-link-input"),
        radius_emoji_suggestions: px(s, "radius-emoji-suggestions"),
        radius_emoji_suggestion: px(s, "radius-emoji-suggestion"),
        radius_emoji_panel: px(s, "radius-emoji-panel"),
        radius_emoji_search: px(s, "radius-emoji-search"),
        radius_emoji_tab: px(s, "radius-emoji-tab"),
        radius_emoji_skin: px(s, "radius-emoji-skin"),
        radius_composer_menu: px(s, "radius-composer-menu"),
        radius_composer_menu_row: px(s, "radius-composer-menu-row"),
        radius_send_option: px(s, "radius-send-option"),
        radius_send_button: px(s, "radius-send-button"),
        radius_send_options_button: px(s, "radius-send-options-button"),
        radius_send_menu: px(s, "radius-send-menu"),
        radius_quick_chip: px(s, "radius-quick-chip"),
        radius_schedule_picker: px(s, "radius-schedule-picker"),
        radius_schedule_field: px(s, "radius-schedule-field"),
        radius_schedule_button: px(s, "radius-schedule-button"),
        radius_schedule_day_cell: px(s, "radius-schedule-day-cell"),
        radius_scheduled_bubble: px(s, "radius-scheduled-bubble"),
        radius_header_menu: px(s, "radius-header-menu"),
        radius_find_box: px(s, "radius-find-box"),
        radius_header_tab: px(s, "radius-header-tab"),
        radius_header_tab_line: px(s, "radius-header-tab-line"),
        radius_header_tab_focus: px(s, "radius-header-tab-focus"),
        radius_rename_box: px(s, "radius-rename-box"),
        radius_people_button: px(s, "radius-people-button"),
        radius_jump_pill: px(s, "radius-jump-pill"),
        radius_history_pill: px(s, "radius-history-pill"),
        radius_image_cell: px(s, "radius-image-cell"),
        radius_message_bubble: px(s, "radius-message-bubble"),
        radius_message_bubble_tight: px(s, "radius-message-bubble-tight"),
        radius_quote: px(s, "radius-quote"),
        radius_message_actions: px(s, "radius-message-actions"),
        radius_quick_reaction: px(s, "radius-quick-reaction"),
        radius_row_focus: px(s, "radius-row-focus"),
        radius_posts_link: px(s, "radius-posts-link"),
        radius_announcement_chip: px(s, "radius-announcement-chip"),
        radius_announcement_headline: px(s, "radius-announcement-headline"),
        radius_announcement_colour: px(s, "radius-announcement-colour"),
        radius_post_card: px(s, "radius-post-card"),
        radius_filter_row: px(s, "radius-filter-row"),
        radius_filter_chip: px(s, "radius-filter-chip"),
        radius_filter_chip_clear: px(s, "radius-filter-chip-clear"),
        radius_filter_menu: px(s, "radius-filter-menu"),
        radius_reactor_row: px(s, "radius-reactor-row"),
        radius_reaction_card: px(s, "radius-reaction-card"),
        radius_toast_button: px(s, "radius-toast-button"),
        radius_toast_header_button: px(s, "radius-toast-header-button"),
        radius_toast_reaction: px(s, "radius-toast-reaction"),
        radius_toast: px(s, "radius-toast"),
        radius_toast_icon: px(s, "radius-toast-icon"),
        radius_toast_reactions: px(s, "radius-toast-reactions"),
        radius_toast_reply: px(s, "radius-toast-reply"),
        radius_toast_reply_send: px(s, "radius-toast-reply-send"),
        radius_toast_menu: px(s, "radius-toast-menu"),
        radius_settings_card: px(s, "radius-settings-card"),
        radius_settings_row_ring: px(s, "radius-settings-row-ring"),
        radius_zoom_button: px(s, "radius-zoom-button"),
        radius_choice_radio: px(s, "radius-choice-radio"),
        radius_settings_widget_ring: px(s, "radius-settings-widget-ring"),
        radius_settings_nav_item: px(s, "radius-settings-nav-item"),
        radius_settings_nav_mark: px(s, "radius-settings-nav-mark"),
        radius_theme_tile: px(s, "radius-theme-tile"),
        radius_theme_tile_dot: px(s, "radius-theme-tile-dot"),
        radius_theme_tile_bar: px(s, "radius-theme-tile-bar"),
        radius_theme_tile_ring: px(s, "radius-theme-tile-ring"),
        radius_settings_select_button: px(s, "radius-settings-select-button"),
        radius_settings_select_option: px(s, "radius-settings-select-option"),
        radius_preview_rail_mark: px(s, "radius-preview-rail-mark"),
        radius_preview_rail_badge: px(s, "radius-preview-rail-badge"),
        radius_preview_chat_row: px(s, "radius-preview-chat-row"),
        radius_preview_avatar: px(s, "radius-preview-avatar"),
        radius_preview_presence: px(s, "radius-preview-presence"),
        radius_preview_chat_badge: px(s, "radius-preview-chat-badge"),
        radius_theme_preview: px(s, "radius-theme-preview"),
        radius_preview_search: px(s, "radius-preview-search"),
        radius_preview_bubble: px(s, "radius-preview-bubble"),
        radius_preview_code: px(s, "radius-preview-code"),
        radius_preview_box: px(s, "radius-preview-box"),
        radius_preview_send: px(s, "radius-preview-send"),
        radius_dry_run_row: px(s, "radius-dry-run-row"),
        radius_settings_quick_reaction: px(s, "radius-settings-quick-reaction"),
        radius_accent_swatch: px(s, "radius-accent-swatch"),
        radius_test_meter: px(s, "radius-test-meter"),
        radius_settings_progress: px(s, "radius-settings-progress"),
        radius_report_json: px(s, "radius-report-json"),
        radius_settings_notice: px(s, "radius-settings-notice"),
        radius_status_menu_row: px(s, "radius-status-menu-row"),
        radius_fly_panel: px(s, "radius-fly-panel"),
        radius_account_entry: px(s, "radius-account-entry"),
        radius_account_entry_icon: px(s, "radius-account-entry-icon"),
        radius_profile_menu: px(s, "radius-profile-menu"),
        radius_profile_menu_photo: px(s, "radius-profile-menu-photo"),
        radius_call_audio_menu: px(s, "radius-call-audio-menu"),
        radius_call_camera_menu: px(s, "radius-call-camera-menu"),
        radius_call_keypad: px(s, "radius-call-keypad"),
        radius_sharing_banner: px(s, "radius-sharing-banner"),
        radius_view_menu: px(s, "radius-view-menu"),
        radius_leave_menu: px(s, "radius-leave-menu"),
        radius_leave_confirm: px(s, "radius-leave-confirm"),
        radius_share_picker: px(s, "radius-share-picker"),
        radius_share_menu: px(s, "radius-share-menu"),
        radius_call_transfer: px(s, "radius-call-transfer"),
        radius_clip_recorder: px(s, "radius-clip-recorder"),
        radius_video_preview: px(s, "radius-video-preview"),
        radius_engage_post: px(s, "radius-engage-post"),
        radius_engage_new_post: px(s, "radius-engage-new-post"),
        radius_engage_error: px(s, "radius-engage-error"),
        radius_storyline_card: px(s, "radius-storyline-card"),
        radius_storyline_compose: px(s, "radius-storyline-compose"),
        radius_waiting_panel: px(s, "radius-waiting-panel"),
        weight_app_tile_letter: num(s, "weight-app-tile-letter"),
        weight_nav_row_active: num(s, "weight-nav-row-active"),
        weight_nav_row: num(s, "weight-nav-row"),
        weight_nav_header: num(s, "weight-nav-header"),
        weight_app_card_title: num(s, "weight-app-card-title"),
        weight_file_card_kind: num(s, "weight-file-card-kind"),
        weight_attach_title: num(s, "weight-attach-title"),
        weight_loop_card_icon: num(s, "weight-loop-card-icon"),
        weight_meet_card_join: num(s, "weight-meet-card-join"),
        weight_card_banner: num(s, "weight-card-banner"),
        weight_card_fact_label: num(s, "weight-card-fact-label"),
        weight_date_month: num(s, "weight-date-month"),
        weight_drop_zone: num(s, "weight-drop-zone"),
        weight_empty_state_title: num(s, "weight-empty-state-title"),
        weight_page_empty_title: num(s, "weight-page-empty-title"),
        weight_gif_tab_active: num(s, "weight-gif-tab-active"),
        weight_gif_tab: num(s, "weight-gif-tab"),
        weight_loop_input_bold: num(s, "weight-loop-input-bold"),
        weight_loop_input: num(s, "weight-loop-input"),
        weight_loop_header: num(s, "weight-loop-header"),
        weight_oof_notice_title: num(s, "weight-oof-notice-title"),
        weight_pinned_sender: num(s, "weight-pinned-sender"),
        weight_save_format_title: num(s, "weight-save-format-title"),
        weight_seen_by_title: num(s, "weight-seen-by-title"),
        weight_select_bar_button: num(s, "weight-select-bar-button"),
        weight_snippet_name: num(s, "weight-snippet-name"),
        weight_voice_speed: num(s, "weight-voice-speed"),
        weight_reply_bar_author: num(s, "weight-reply-bar-author"),
        weight_composer_subject: num(s, "weight-composer-subject"),
        weight_pending_chip_name: num(s, "weight-pending-chip-name"),
        weight_importance_tag: num(s, "weight-importance-tag"),
        weight_dictation_status: num(s, "weight-dictation-status"),
        weight_apps_row_letter: num(s, "weight-apps-row-letter"),
        weight_apps_title: num(s, "weight-apps-title"),
        weight_apps_label: num(s, "weight-apps-label"),
        weight_apps_heading: num(s, "weight-apps-heading"),
        weight_format_button_bold: num(s, "weight-format-button-bold"),
        weight_format_button: num(s, "weight-format-button"),
        weight_format_toggle: num(s, "weight-format-toggle"),
        weight_format_preview_title: num(s, "weight-format-preview-title"),
        weight_format_popup_label: num(s, "weight-format-popup-label"),
        weight_emoji_recent: num(s, "weight-emoji-recent"),
        weight_schedule_title: num(s, "weight-schedule-title"),
        weight_schedule_continue: num(s, "weight-schedule-continue"),
        weight_schedule_month: num(s, "weight-schedule-month"),
        weight_header_tab_active: num(s, "weight-header-tab-active"),
        weight_header_tab: num(s, "weight-header-tab"),
        weight_chat_column_title: num(s, "weight-chat-column-title"),
        weight_jump_pill: num(s, "weight-jump-pill"),
        weight_history_pill_action: num(s, "weight-history-pill-action"),
        weight_post_sender: num(s, "weight-post-sender"),
        weight_image_overflow: num(s, "weight-image-overflow"),
        weight_new_line: num(s, "weight-new-line"),
        weight_bubble_sender: num(s, "weight-bubble-sender"),
        weight_importance: num(s, "weight-importance"),
        weight_subject: num(s, "weight-subject"),
        weight_quote_author: num(s, "weight-quote-author"),
        weight_undo: num(s, "weight-undo"),
        weight_translate_link: num(s, "weight-translate-link"),
        weight_failed_action: num(s, "weight-failed-action"),
        weight_posts_link_bold: num(s, "weight-posts-link-bold"),
        weight_posts_link: num(s, "weight-posts-link"),
        weight_post_reply: num(s, "weight-post-reply"),
        weight_thread_title: num(s, "weight-thread-title"),
        weight_filter_chip_active: num(s, "weight-filter-chip-active"),
        weight_filter_chip: num(s, "weight-filter-chip"),
        weight_toast_button: num(s, "weight-toast-button"),
        weight_toast_app: num(s, "weight-toast-app"),
        weight_toast_title: num(s, "weight-toast-title"),
        weight_settings_section_title: num(s, "weight-settings-section-title"),
        weight_settings_nav_item_active: num(s, "weight-settings-nav-item-active"),
        weight_settings_nav_item: num(s, "weight-settings-nav-item"),
        weight_theme_tile_name_checked: num(s, "weight-theme-tile-name-checked"),
        weight_theme_tile_name: num(s, "weight-theme-tile-name"),
        weight_theme_colour_row_name: num(s, "weight-theme-colour-row-name"),
        weight_preview_rail_badge: num(s, "weight-preview-rail-badge"),
        weight_preview_avatar_initials: num(s, "weight-preview-avatar-initials"),
        weight_preview_chat_name_unread: num(s, "weight-preview-chat-name-unread"),
        weight_preview_chat_name: num(s, "weight-preview-chat-name"),
        weight_preview_chat_badge: num(s, "weight-preview-chat-badge"),
        weight_preview_list_title: num(s, "weight-preview-list-title"),
        weight_preview_chat_title: num(s, "weight-preview-chat-title"),
        weight_preview_link: num(s, "weight-preview-link"),
        weight_preview_mention: num(s, "weight-preview-mention"),
        weight_preview_send: num(s, "weight-preview-send"),
        weight_theme_editor_heading: num(s, "weight-theme-editor-heading"),
        weight_accounts_org: num(s, "weight-accounts-org"),
        weight_accounts_code: num(s, "weight-accounts-code"),
        weight_accounts_added: num(s, "weight-accounts-added"),
        weight_notify_type_group: num(s, "weight-notify-type-group"),
        weight_accent_swatch_glyph: num(s, "weight-accent-swatch-glyph"),
        weight_storage_row_bold: num(s, "weight-storage-row-bold"),
        weight_storage_row: num(s, "weight-storage-row"),
        weight_speech_status: num(s, "weight-speech-status"),
        weight_report_status: num(s, "weight-report-status"),
        weight_snippet_form_title: num(s, "weight-snippet-form-title"),
        weight_settings_nav_title: num(s, "weight-settings-nav-title"),
        weight_settings_page_title: num(s, "weight-settings-page-title"),
        weight_profile_menu_org: num(s, "weight-profile-menu-org"),
        weight_profile_menu_name: num(s, "weight-profile-menu-name"),
        weight_profile_menu_accounts: num(s, "weight-profile-menu-accounts"),
        weight_account_entry_active: num(s, "weight-account-entry-active"),
        weight_account_entry: num(s, "weight-account-entry"),
        pad_nav_row_start: px(s, "pad-nav-row-start"),
        pad_nav_row_end: px(s, "pad-nav-row-end"),
        pad_app_card: px(s, "pad-app-card"),
        pad_file_card_menu: px(s, "pad-file-card-menu"),
        pad_attach_card: px(s, "pad-attach-card"),
        pad_card_row_side: px(s, "pad-card-row-side"),
        pad_card_banner_y: px(s, "pad-card-banner-y"),
        pad_card_row_y: px(s, "pad-card-row-y"),
        pad_card_actions_top: px(s, "pad-card-actions-top"),
        pad_code_block_start: px(s, "pad-code-block-start"),
        pad_code_block_y: px(s, "pad-code-block-y"),
        pad_code_block_end: px(s, "pad-code-block-end"),
        pad_empty_state_action: px(s, "pad-empty-state-action"),
        pad_page_empty: px(s, "pad-page-empty"),
        pad_page_empty_action: px(s, "pad-page-empty-action"),
        pad_gif_picker: px(s, "pad-gif-picker"),
        pad_loop_editor: px(s, "pad-loop-editor"),
        pad_mention_row: px(s, "pad-mention-row"),
        pad_message_table: px(s, "pad-message-table"),
        pad_message_cell_x: px(s, "pad-message-cell-x"),
        pad_message_cell_y: px(s, "pad-message-cell-y"),
        pad_oof_notice_x: px(s, "pad-oof-notice-x"),
        pad_oof_notice_y: px(s, "pad-oof-notice-y"),
        pad_pinned_start: px(s, "pad-pinned-start"),
        pad_pinned_end: px(s, "pad-pinned-end"),
        pad_reaction_picker: px(s, "pad-reaction-picker"),
        pad_reaction_search: px(s, "pad-reaction-search"),
        pad_seen_by_header: px(s, "pad-seen-by-header"),
        pad_seen_by_bottom: px(s, "pad-seen-by-bottom"),
        pad_seen_by_row: px(s, "pad-seen-by-row"),
        pad_select_bar: px(s, "pad-select-bar"),
        pad_snippet_picker: px(s, "pad-snippet-picker"),
        pad_snippet_row: px(s, "pad-snippet-row"),
        pad_spell_menu: px(s, "pad-spell-menu"),
        pad_reply_bar: px(s, "pad-reply-bar"),
        pad_composer_side: px(s, "pad-composer-side"),
        pad_composer_bottom: px(s, "pad-composer-bottom"),
        pad_composer_top: px(s, "pad-composer-top"),
        pad_composer_subject: px(s, "pad-composer-subject"),
        pad_composer_extension: px(s, "pad-composer-extension"),
        pad_pending_chip: px(s, "pad-pending-chip"),
        pad_importance_start: px(s, "pad-importance-start"),
        pad_importance_top: px(s, "pad-importance-top"),
        pad_composer_toolbar_side: px(s, "pad-composer-toolbar-side"),
        pad_composer_toolbar_bottom: px(s, "pad-composer-toolbar-bottom"),
        pad_dictation: px(s, "pad-dictation"),
        pad_voice_recorder_side: px(s, "pad-voice-recorder-side"),
        pad_apps_row_side: px(s, "pad-apps-row-side"),
        pad_apps_row_tile: px(s, "pad-apps-row-tile"),
        pad_apps_panel: px(s, "pad-apps-panel"),
        pad_format_preview: px(s, "pad-format-preview"),
        pad_format_bar_side: px(s, "pad-format-bar-side"),
        pad_format_bar_top: px(s, "pad-format-bar-top"),
        pad_format_colours: px(s, "pad-format-colours"),
        pad_format_menu: px(s, "pad-format-menu"),
        pad_format_form: px(s, "pad-format-form"),
        pad_emoji_suggestions: px(s, "pad-emoji-suggestions"),
        pad_emoji_suggestion: px(s, "pad-emoji-suggestion"),
        pad_emoji_panel: px(s, "pad-emoji-panel"),
        pad_composer_menu: px(s, "pad-composer-menu"),
        pad_composer_menu_row: px(s, "pad-composer-menu-row"),
        pad_send_option_side: px(s, "pad-send-option-side"),
        pad_send_menu: px(s, "pad-send-menu"),
        pad_schedule_picker: px(s, "pad-schedule-picker"),
        pad_schedule_field: px(s, "pad-schedule-field"),
        pad_schedule_calendar: px(s, "pad-schedule-calendar"),
        pad_schedule_banner_side: px(s, "pad-schedule-banner-side"),
        pad_schedule_banner_top: px(s, "pad-schedule-banner-top"),
        pad_scheduled_list_side: px(s, "pad-scheduled-list-side"),
        pad_scheduled_list_top: px(s, "pad-scheduled-list-top"),
        pad_scheduled_bubble: px(s, "pad-scheduled-bubble"),
        pad_scheduled_bubble_start: px(s, "pad-scheduled-bubble-start"),
        pad_header_menu: px(s, "pad-header-menu"),
        pad_find_bar_start: px(s, "pad-find-bar-start"),
        pad_find_bar_end: px(s, "pad-find-bar-end"),
        pad_header_tab: px(s, "pad-header-tab"),
        pad_pane_header_start: px(s, "pad-pane-header-start"),
        pad_pane_header_end: px(s, "pad-pane-header-end"),
        pad_chat_column_start: px(s, "pad-chat-column-start"),
        pad_chat_column_end: px(s, "pad-chat-column-end"),
        pad_chat_column_end_closable: px(s, "pad-chat-column-end-closable"),
        pad_jump_bar_y: px(s, "pad-jump-bar-y"),
        pad_chat_unavailable_x: px(s, "pad-chat-unavailable-x"),
        pad_history_pill_x: px(s, "pad-history-pill-x"),
        pad_chat_empty_x: px(s, "pad-chat-empty-x"),
        pad_post_heading_top: px(s, "pad-post-heading-top"),
        pad_post_item_top: px(s, "pad-post-item-top"),
        pad_post_block_top: px(s, "pad-post-block-top"),
        pad_post_item_start: px(s, "pad-post-item-start"),
        pad_post_item_indent: px(s, "pad-post-item-indent"),
        pad_message_row_select: px(s, "pad-message-row-select"),
        pad_message_row_post_x: px(s, "pad-message-row-post-x"),
        pad_message_row_x: px(s, "pad-message-row-x"),
        pad_message_row_head_tight: px(s, "pad-message-row-head-tight"),
        pad_message_row_head: px(s, "pad-message-row-head"),
        pad_message_row_top: px(s, "pad-message-row-top"),
        pad_day_line_y: px(s, "pad-day-line-y"),
        pad_new_line_y: px(s, "pad-new-line-y"),
        pad_bubble_x_flat: px(s, "pad-bubble-x-flat"),
        pad_bubble_x: px(s, "pad-bubble-x"),
        pad_bubble_top_flat: px(s, "pad-bubble-top-flat"),
        pad_bubble_top: px(s, "pad-bubble-top"),
        pad_bubble_bottom_flat: px(s, "pad-bubble-bottom-flat"),
        pad_bubble_bottom: px(s, "pad-bubble-bottom"),
        pad_quote: px(s, "pad-quote"),
        pad_message_actions: px(s, "pad-message-actions"),
        pad_announcement_bar_x: px(s, "pad-announcement-bar-x"),
        pad_divider_top: px(s, "pad-divider-top"),
        pad_divider_bottom: px(s, "pad-divider-bottom"),
        pad_post_card_top: px(s, "pad-post-card-top"),
        pad_post_card_bottom: px(s, "pad-post-card-bottom"),
        pad_post_card_body_top: px(s, "pad-post-card-body-top"),
        pad_post_replies_x: px(s, "pad-post-replies-x"),
        pad_post_replies_top: px(s, "pad-post-replies-top"),
        pad_post_reply_start: px(s, "pad-post-reply-start"),
        pad_post_reactions_start: px(s, "pad-post-reactions-start"),
        pad_thread_header_start: px(s, "pad-thread-header-start"),
        pad_thread_header_end: px(s, "pad-thread-header-end"),
        pad_thread_bottom: px(s, "pad-thread-bottom"),
        pad_thread_divider_x: px(s, "pad-thread-divider-x"),
        pad_filter_row_x: px(s, "pad-filter-row-x"),
        pad_posts_bar_x: px(s, "pad-posts-bar-x"),
        pad_filter_menu: px(s, "pad-filter-menu"),
        pad_order_menu: px(s, "pad-order-menu"),
        pad_reactor_row_x: px(s, "pad-reactor-row-x"),
        pad_reaction_card: px(s, "pad-reaction-card"),
        pad_toast: px(s, "pad-toast"),
        pad_toast_reactions: px(s, "pad-toast-reactions"),
        pad_toast_reply_start: px(s, "pad-toast-reply-start"),
        pad_toast_reply_end: px(s, "pad-toast-reply-end"),
        pad_settings_page: px(s, "pad-settings-page"),
        pad_settings_page_narrow: px(s, "pad-settings-page-narrow"),
        pad_settings_row_x: px(s, "pad-settings-row-x"),
        pad_settings_row_y: px(s, "pad-settings-row-y"),
        pad_settings_nav: px(s, "pad-settings-nav"),
        pad_settings_card: px(s, "pad-settings-card"),
        pad_settings_section_title: px(s, "pad-settings-section-title"),
        pad_zoom_row_label: px(s, "pad-zoom-row-label"),
        pad_zoom_row_stepper: px(s, "pad-zoom-row-stepper"),
        pad_settings_choice_pill: px(s, "pad-settings-choice-pill"),
        pad_page_note: px(s, "pad-page-note"),
        pad_accounts_group: px(s, "pad-accounts-group"),
        pad_settings_notice_x: px(s, "pad-settings-notice-x"),
        pad_settings_notice_y: px(s, "pad-settings-notice-y"),
        pad_settings_notice_edge: px(s, "pad-settings-notice-edge"),
        pad_fly_panel: px(s, "pad-fly-panel"),
        pad_status_menu_row_start: px(s, "pad-status-menu-row-start"),
        pad_status_menu_row_end: px(s, "pad-status-menu-row-end"),
        pad_account_entry_start: px(s, "pad-account-entry-start"),
        pad_account_entry_end: px(s, "pad-account-entry-end"),
        pad_account_entry_y: px(s, "pad-account-entry-y"),
        pad_profile_menu_top: px(s, "pad-profile-menu-top"),
        pad_profile_menu_bottom: px(s, "pad-profile-menu-bottom"),
        pad_profile_menu_x: px(s, "pad-profile-menu-x"),
        pad_profile_menu_card_top: px(s, "pad-profile-menu-card-top"),
        pad_profile_menu_card_bottom: px(s, "pad-profile-menu-card-bottom"),
        pad_profile_menu_editor_top: px(s, "pad-profile-menu-editor-top"),
        pad_dialog_actions_top: px(s, "pad-dialog-actions-top"),
        pad_preview_rail_top: px(s, "pad-preview-rail-top"),
        pad_preview_chat_list: px(s, "pad-preview-chat-list"),
        pad_preview_messages_compact: px(s, "pad-preview-messages-compact"),
        pad_preview_messages: px(s, "pad-preview-messages"),
        pad_theme_editor_colours_end: px(s, "pad-theme-editor-colours-end"),
        gap_nav_row: px(s, "gap-nav-row"),
        gap_app_card: px(s, "gap-app-card"),
        gap_app_card_text: px(s, "gap-app-card-text"),
        gap_app_card_title: px(s, "gap-app-card-title"),
        gap_attach_card: px(s, "gap-attach-card"),
        gap_card_fact: px(s, "gap-card-fact"),
        gap_card_columns: px(s, "gap-card-columns"),
        gap_card_column: px(s, "gap-card-column"),
        gap_card_actions: px(s, "gap-card-actions"),
        gap_card_input: px(s, "gap-card-input"),
        gap_card_choices: px(s, "gap-card-choices"),
        gap_card_choice: px(s, "gap-card-choice"),
        gap_date_time_field: px(s, "gap-date-time-field"),
        gap_date_time_row: px(s, "gap-date-time-row"),
        gap_dial_keys: px(s, "gap-dial-keys"),
        gap_empty_state: px(s, "gap-empty-state"),
        gap_empty_state_compact: px(s, "gap-empty-state-compact"),
        gap_page_empty: px(s, "gap-page-empty"),
        gap_gif_picker: px(s, "gap-gif-picker"),
        gap_gif_tabs: px(s, "gap-gif-tabs"),
        gap_level_meter: px(s, "gap-level-meter"),
        gap_loop_editor: px(s, "gap-loop-editor"),
        gap_loop_header: px(s, "gap-loop-header"),
        gap_loop_row: px(s, "gap-loop-row"),
        gap_loop_chips: px(s, "gap-loop-chips"),
        gap_mention_row: px(s, "gap-mention-row"),
        gap_oof_notice: px(s, "gap-oof-notice"),
        gap_person_picker: px(s, "gap-person-picker"),
        gap_pinned: px(s, "gap-pinned"),
        gap_pinned_text: px(s, "gap-pinned-text"),
        gap_reaction_picker: px(s, "gap-reaction-picker"),
        gap_reaction_search: px(s, "gap-reaction-search"),
        gap_reaction_grid: px(s, "gap-reaction-grid"),
        gap_seen_by_row: px(s, "gap-seen-by-row"),
        gap_select_bar: px(s, "gap-select-bar"),
        gap_choice_pill_row: px(s, "gap-choice-pill-row"),
        gap_waveform: px(s, "gap-waveform"),
        gap_voice_transcript: px(s, "gap-voice-transcript"),
        gap_voice_player: px(s, "gap-voice-player"),
        gap_voice_player_row: px(s, "gap-voice-player-row"),
        gap_voice_info: px(s, "gap-voice-info"),
        gap_voice_clock: px(s, "gap-voice-clock"),
        gap_voice_switch: px(s, "gap-voice-switch"),
        gap_voice_status: px(s, "gap-voice-status"),
        gap_reply_bar: px(s, "gap-reply-bar"),
        gap_pending_chip: px(s, "gap-pending-chip"),
        gap_composer_toolbar: px(s, "gap-composer-toolbar"),
        gap_dictation: px(s, "gap-dictation"),
        gap_dictation_text: px(s, "gap-dictation-text"),
        gap_dictation_status: px(s, "gap-dictation-status"),
        gap_voice_recorder: px(s, "gap-voice-recorder"),
        gap_voice_recorder_status: px(s, "gap-voice-recorder-status"),
        gap_voice_recorder_clock: px(s, "gap-voice-recorder-clock"),
        gap_voice_recorder_preview: px(s, "gap-voice-recorder-preview"),
        gap_apps_row: px(s, "gap-apps-row"),
        gap_apps_panel: px(s, "gap-apps-panel"),
        gap_apps_head: px(s, "gap-apps-head"),
        gap_apps_commands: px(s, "gap-apps-commands"),
        gap_apps_section: px(s, "gap-apps-section"),
        gap_apps_actions: px(s, "gap-apps-actions"),
        gap_apps_cards: px(s, "gap-apps-cards"),
        gap_apps_card_row: px(s, "gap-apps-card-row"),
        gap_stepper: px(s, "gap-stepper"),
        gap_format_preview: px(s, "gap-format-preview"),
        gap_format_preview_parts: px(s, "gap-format-preview-parts"),
        gap_format_bar: px(s, "gap-format-bar"),
        gap_format_colours: px(s, "gap-format-colours"),
        gap_format_swatches: px(s, "gap-format-swatches"),
        gap_format_menu: px(s, "gap-format-menu"),
        gap_format_list: px(s, "gap-format-list"),
        gap_format_form: px(s, "gap-format-form"),
        gap_format_form_row: px(s, "gap-format-form-row"),
        gap_emoji_suggestion: px(s, "gap-emoji-suggestion"),
        gap_emoji_panel: px(s, "gap-emoji-panel"),
        gap_emoji_tabs: px(s, "gap-emoji-tabs"),
        gap_emoji_skin: px(s, "gap-emoji-skin"),
        gap_composer_menu: px(s, "gap-composer-menu"),
        gap_composer_menu_row: px(s, "gap-composer-menu-row"),
        gap_send_option: px(s, "gap-send-option"),
        gap_schedule_picker: px(s, "gap-schedule-picker"),
        gap_schedule_row: px(s, "gap-schedule-row"),
        gap_schedule_field: px(s, "gap-schedule-field"),
        gap_schedule_messages: px(s, "gap-schedule-messages"),
        gap_schedule_buttons: px(s, "gap-schedule-buttons"),
        gap_schedule_calendar: px(s, "gap-schedule-calendar"),
        gap_schedule_month_head: px(s, "gap-schedule-month-head"),
        gap_schedule_banner: px(s, "gap-schedule-banner"),
        gap_scheduled_list: px(s, "gap-scheduled-list"),
        gap_scheduled_bubble: px(s, "gap-scheduled-bubble"),
        gap_scheduled_head: px(s, "gap-scheduled-head"),
        gap_remove_history: px(s, "gap-remove-history"),
        gap_remove_history_buttons: px(s, "gap-remove-history-buttons"),
        gap_find_bar: px(s, "gap-find-bar"),
        gap_pane_header: px(s, "gap-pane-header"),
        gap_chat_column: px(s, "gap-chat-column"),
        gap_jump_bar: px(s, "gap-jump-bar"),
        gap_chat_unavailable: px(s, "gap-chat-unavailable"),
        gap_history_pill: px(s, "gap-history-pill"),
        gap_chat_empty: px(s, "gap-chat-empty"),
        gap_post_header: px(s, "gap-post-header"),
        gap_post_item: px(s, "gap-post-item"),
        gap_message_row_tight: px(s, "gap-message-row-tight"),
        gap_message_row: px(s, "gap-message-row"),
        gap_day_line: px(s, "gap-day-line"),
        gap_new_line: px(s, "gap-new-line"),
        gap_message_line: px(s, "gap-message-line"),
        gap_bubble_post: px(s, "gap-bubble-post"),
        gap_bubble_tight: px(s, "gap-bubble-tight"),
        gap_bubble_flat: px(s, "gap-bubble-flat"),
        gap_bubble: px(s, "gap-bubble"),
        gap_bubble_header: px(s, "gap-bubble-header"),
        gap_quote: px(s, "gap-quote"),
        gap_deleted_line: px(s, "gap-deleted-line"),
        gap_message_parts: px(s, "gap-message-parts"),
        gap_translate_line: px(s, "gap-translate-line"),
        gap_reaction_row: px(s, "gap-reaction-row"),
        gap_failed_line: px(s, "gap-failed-line"),
        gap_reply_link: px(s, "gap-reply-link"),
        gap_receipt: px(s, "gap-receipt"),
        gap_receipt_overlap: px(s, "gap-receipt-overlap"),
        gap_receipt_compact: px(s, "gap-receipt-compact"),
        gap_announcement_bar: px(s, "gap-announcement-bar"),
        gap_announcement_colours: px(s, "gap-announcement-colours"),
        gap_divider: px(s, "gap-divider"),
        gap_post_card: px(s, "gap-post-card"),
        gap_post_replies: px(s, "gap-post-replies"),
        gap_post_reply: px(s, "gap-post-reply"),
        gap_post_reactions: px(s, "gap-post-reactions"),
        gap_thread_header: px(s, "gap-thread-header"),
        gap_thread_title: px(s, "gap-thread-title"),
        gap_filter_row: px(s, "gap-filter-row"),
        gap_posts_bar: px(s, "gap-posts-bar"),
        gap_posts_empty: px(s, "gap-posts-empty"),
        gap_reactor_row: px(s, "gap-reactor-row"),
        gap_toast: px(s, "gap-toast"),
        gap_toast_header: px(s, "gap-toast-header"),
        gap_toast_message: px(s, "gap-toast-message"),
        gap_toast_text: px(s, "gap-toast-text"),
        gap_toast_reactions: px(s, "gap-toast-reactions"),
        gap_toast_actions: px(s, "gap-toast-actions"),
        gap_toast_reply: px(s, "gap-toast-reply"),
        gap_toasts_square: px(s, "gap-toasts-square"),
        gap_toasts: px(s, "gap-toasts"),
        gap_settings_section: px(s, "gap-settings-section"),
        gap_settings_heading: px(s, "gap-settings-heading"),
        gap_settings_control: px(s, "gap-settings-control"),
        gap_settings_section_title: px(s, "gap-settings-section-title"),
        gap_settings_row_stack: px(s, "gap-settings-row-stack"),
        gap_settings_row_text: px(s, "gap-settings-row-text"),
        gap_settings_row_control: px(s, "gap-settings-row-control"),
        gap_settings_block: px(s, "gap-settings-block"),
        gap_settings_page: px(s, "gap-settings-page"),
        gap_zoom_row: px(s, "gap-zoom-row"),
        gap_settings_select: px(s, "gap-settings-select"),
        gap_settings_select_list: px(s, "gap-settings-select-list"),
        gap_settings_nav: px(s, "gap-settings-nav"),
        gap_settings_nav_header: px(s, "gap-settings-nav-header"),
        gap_quick_reactions: px(s, "gap-quick-reactions"),
        gap_accounts_group: px(s, "gap-accounts-group"),
        gap_accounts_entry: px(s, "gap-accounts-entry"),
        gap_accounts_add: px(s, "gap-accounts-add"),
        gap_accounts_added: px(s, "gap-accounts-added"),
        gap_accounts_actions: px(s, "gap-accounts-actions"),
        gap_keyword_add: px(s, "gap-keyword-add"),
        gap_zone_picker: px(s, "gap-zone-picker"),
        gap_quiet_hours: px(s, "gap-quiet-hours"),
        gap_quiet_hours_fields: px(s, "gap-quiet-hours-fields"),
        gap_sound_row: px(s, "gap-sound-row"),
        gap_theme_actions: px(s, "gap-theme-actions"),
        gap_theme_buttons: px(s, "gap-theme-buttons"),
        gap_theme_schedule: px(s, "gap-theme-schedule"),
        gap_accent_swatches: px(s, "gap-accent-swatches"),
        gap_text_size: px(s, "gap-text-size"),
        gap_test_meter: px(s, "gap-test-meter"),
        gap_call_target_row: px(s, "gap-call-target-row"),
        gap_ringtone: px(s, "gap-ringtone"),
        gap_storage_actions: px(s, "gap-storage-actions"),
        gap_speech_actions: px(s, "gap-speech-actions"),
        gap_report_entry: px(s, "gap-report-entry"),
        gap_snippet_form: px(s, "gap-snippet-form"),
        gap_snippet_form_actions: px(s, "gap-snippet-form-actions"),
        gap_status_menu_row: px(s, "gap-status-menu-row"),
        gap_account_entry: px(s, "gap-account-entry"),
        gap_profile_menu: px(s, "gap-profile-menu"),
        gap_profile_menu_org: px(s, "gap-profile-menu-org"),
        gap_profile_menu_card: px(s, "gap-profile-menu-card"),
        gap_profile_menu_name: px(s, "gap-profile-menu-name"),
        gap_profile_menu_link: px(s, "gap-profile-menu-link"),
        gap_profile_menu_oof: px(s, "gap-profile-menu-oof"),
        gap_profile_menu_editor: px(s, "gap-profile-menu-editor"),
        gap_profile_menu_editor_row: px(s, "gap-profile-menu-editor-row"),
        gap_profile_menu_confirm: px(s, "gap-profile-menu-confirm"),
        gap_profile_menu_confirm_actions: px(s, "gap-profile-menu-confirm-actions"),
        gap_profile_menu_custom: px(s, "gap-profile-menu-custom"),
        gap_confirm_dialog: px(s, "gap-confirm-dialog"),
        gap_dialog_actions: px(s, "gap-dialog-actions"),
        gap_preview_chat_list: px(s, "gap-preview-chat-list"),
        gap_preview_messages_compact: px(s, "gap-preview-messages-compact"),
        gap_preview_messages: px(s, "gap-preview-messages"),
        gap_theme_colour_row: px(s, "gap-theme-colour-row"),
        gap_theme_colour_row_swatches: px(s, "gap-theme-colour-row-swatches"),
        gap_theme_editor_preview: px(s, "gap-theme-editor-preview"),
        gap_theme_editor_colours: px(s, "gap-theme-editor-colours"),
        gap_theme_editor_rows: px(s, "gap-theme-editor-rows"),
        gap_theme_editor_adjusted: px(s, "gap-theme-editor-adjusted"),
        elev_file_card_menu: px(s, "elev-file-card-menu"),
        elev_reaction_picker: px(s, "elev-reaction-picker"),
        elev_seen_by: px(s, "elev-seen-by"),
        elev_spell_menu: px(s, "elev-spell-menu"),
        elev_apps_panel: px(s, "elev-apps-panel"),
        elev_thread_panel: px(s, "elev-thread-panel"),
        elev_reaction_card: px(s, "elev-reaction-card"),
        elev_toast: px(s, "elev-toast"),
        elev_toast_reactions: px(s, "elev-toast-reactions"),
        elev_toast_menu: px(s, "elev-toast-menu"),
        elev_fly_panel: px(s, "elev-fly-panel"),
        elev_profile_menu: px(s, "elev-profile-menu"),
        pad_app_rail_top: px(s, "pad-app-rail-top"),
        radius_rail_item: px(s, "radius-rail-item"),
        radius_rail_mark: px(s, "radius-rail-mark"),
        gap_rail_item: px(s, "gap-rail-item"),
        text_rail_label: px(s, "text-rail-label"),
        radius_rail_badge: px(s, "radius-rail-badge"),
        text_rail_badge: px(s, "text-rail-badge"),
        weight_rail_badge: num(s, "weight-rail-badge"),
        gap_form_field: px(s, "gap-form-field"),
        text_form_field_label: px(s, "text-form-field-label"),
        gap_form_field_row: px(s, "gap-form-field-row"),
        gap_form_field_date: px(s, "gap-form-field-date"),
        gap_rail_apps: px(s, "gap-rail-apps"),
        radius_flyout_row: px(s, "radius-flyout-row"),
        pad_flyout_row: px(s, "pad-flyout-row"),
        gap_flyout_row: px(s, "gap-flyout-row"),
        text_flyout_row_name: px(s, "text-flyout-row-name"),
        text_flyout_row_detail: px(s, "text-flyout-row-detail"),
        radius_flyout_pin: px(s, "radius-flyout-pin"),
        radius_apps_flyout: px(s, "radius-apps-flyout"),
        elev_apps_flyout: px(s, "elev-apps-flyout"),
        pad_apps_flyout: px(s, "pad-apps-flyout"),
        gap_apps_flyout: px(s, "gap-apps-flyout"),
        gap_apps_flyout_head: px(s, "gap-apps-flyout-head"),
        text_apps_flyout_title: px(s, "text-apps-flyout-title"),
        weight_apps_flyout_title: num(s, "weight-apps-flyout-title"),
        text_apps_flyout_note: px(s, "text-apps-flyout-note"),
        pad_apps_form: px(s, "pad-apps-form"),
        gap_apps_form: px(s, "gap-apps-form"),
        text_apps_form_title: px(s, "text-apps-form-title"),
        weight_apps_form_title: num(s, "weight-apps-form-title"),
        text_apps_form_body: px(s, "text-apps-form-body"),
        gap_apps_form_choices: px(s, "gap-apps-form-choices"),
        radius_apps_form_choice: px(s, "radius-apps-form-choice"),
        text_apps_form_choice: px(s, "text-apps-form-choice"),
        text_apps_form_error: px(s, "text-apps-form-error"),
        gap_apps_form_buttons: px(s, "gap-apps-form-buttons"),
        radius_update_chip: px(s, "radius-update-chip"),
        gap_update_chip: px(s, "gap-update-chip"),
        text_update_chip: px(s, "text-update-chip"),
        weight_update_chip: num(s, "weight-update-chip"),
        text_update_chip_tip: px(s, "text-update-chip-tip"),
        pad_app_top_bar: px(s, "pad-app-top-bar"),
        gap_app_top_bar: px(s, "gap-app-top-bar"),
        gap_app_top_bar_title: px(s, "gap-app-top-bar-title"),
        text_app_top_bar_title: px(s, "text-app-top-bar-title"),
        weight_app_top_bar_title: num(s, "weight-app-top-bar-title"),
        text_app_top_bar_status: px(s, "text-app-top-bar-status"),
        radius_others_dot: px(s, "radius-others-dot"),
        radius_nav_button: px(s, "radius-nav-button"),
        radius_top_search: px(s, "radius-top-search"),
        pad_top_search: px(s, "pad-top-search"),
        gap_top_search: px(s, "gap-top-search"),
        text_top_search_input: px(s, "text-top-search-input"),
        radius_top_search_clear: px(s, "radius-top-search-clear"),
        text_top_search_hint: px(s, "text-top-search-hint"),
        pad_drop_section: px(s, "pad-drop-section"),
        text_drop_section: px(s, "text-drop-section"),
        weight_drop_section: num(s, "weight-drop-section"),
        radius_drop_row: px(s, "radius-drop-row"),
        pad_drop_row: px(s, "pad-drop-row"),
        gap_drop_row: px(s, "gap-drop-row"),
        gap_drop_row_text: px(s, "gap-drop-row-text"),
        gap_drop_row_title: px(s, "gap-drop-row-title"),
        text_drop_row_title: px(s, "text-drop-row-title"),
        weight_drop_row_title: num(s, "weight-drop-row-title"),
        text_drop_row_subtitle: px(s, "text-drop-row-subtitle"),
        text_drop_row_time: px(s, "text-drop-row-time"),
        radius_search_dropdown: px(s, "radius-search-dropdown"),
        elev_search_dropdown: px(s, "elev-search-dropdown"),
        text_search_dropdown_empty: px(s, "text-search-dropdown-empty"),
        pad_search_dropdown: px(s, "pad-search-dropdown"),
        radius_more_button: px(s, "radius-more-button"),
        radius_more_menu: px(s, "radius-more-menu"),
        elev_more_menu: px(s, "elev-more-menu"),
        pad_more_menu: px(s, "pad-more-menu"),
        gap_more_menu: px(s, "gap-more-menu"),
        radius_channel_line: px(s, "radius-channel-line"),
        radius_list_mark: px(s, "radius-list-mark"),
        pad_channel_line_start: px(s, "pad-channel-line-start"),
        pad_channel_line_end: px(s, "pad-channel-line-end"),
        gap_channel_line: px(s, "gap-channel-line"),
        text_channel_line: px(s, "text-channel-line"),
        weight_channel_line_unread: num(s, "weight-channel-line-unread"),
        weight_channel_line: num(s, "weight-channel-line"),
        radius_hidden_row: px(s, "radius-hidden-row"),
        pad_hidden_row: px(s, "pad-hidden-row"),
        gap_hidden_row: px(s, "gap-hidden-row"),
        text_hidden_row: px(s, "text-hidden-row"),
        radius_more_row: px(s, "radius-more-row"),
        text_more_row: px(s, "text-more-row"),
        pad_popup_menu: px(s, "pad-popup-menu"),
        pad_filter_empty_top: px(s, "pad-filter-empty-top"),
        pad_filter_empty_bottom: px(s, "pad-filter-empty-bottom"),
        pad_filter_empty_side: px(s, "pad-filter-empty-side"),
        gap_filter_empty: px(s, "gap-filter-empty"),
        text_filter_empty: px(s, "text-filter-empty"),
        radius_chat_row: px(s, "radius-chat-row"),
        pad_chat_row_start: px(s, "pad-chat-row-start"),
        pad_chat_row_end_hover: px(s, "pad-chat-row-end-hover"),
        pad_chat_row_end: px(s, "pad-chat-row-end"),
        gap_chat_row_compact: px(s, "gap-chat-row-compact"),
        gap_chat_row: px(s, "gap-chat-row"),
        radius_channel_badge_compact: px(s, "radius-channel-badge-compact"),
        radius_channel_badge: px(s, "radius-channel-badge"),
        gap_chat_row_text: px(s, "gap-chat-row-text"),
        gap_chat_row_title: px(s, "gap-chat-row-title"),
        text_chat_row_title: px(s, "text-chat-row-title"),
        weight_chat_row_title_unread: num(s, "weight-chat-row-title-unread"),
        weight_chat_row_title: num(s, "weight-chat-row-title"),
        text_chat_row_mention: px(s, "text-chat-row-mention"),
        weight_chat_row_mention: num(s, "weight-chat-row-mention"),
        text_chat_row_time: px(s, "text-chat-row-time"),
        text_chat_row_muted: px(s, "text-chat-row-muted"),
        gap_chat_row_preview: px(s, "gap-chat-row-preview"),
        text_chat_row_draft: px(s, "text-chat-row-draft"),
        weight_chat_row_preview_unread: num(s, "weight-chat-row-preview-unread"),
        weight_chat_row_preview: num(s, "weight-chat-row-preview"),
        text_chat_row_preview: px(s, "text-chat-row-preview"),
        radius_chat_row_unread_dot: px(s, "radius-chat-row-unread-dot"),
        radius_new_message_row: px(s, "radius-new-message-row"),
        pad_new_message_row_start: px(s, "pad-new-message-row-start"),
        pad_new_message_row_end: px(s, "pad-new-message-row-end"),
        gap_new_message_row: px(s, "gap-new-message-row"),
        radius_new_message_avatar: px(s, "radius-new-message-avatar"),
        text_new_message_row: px(s, "text-new-message-row"),
        radius_away_card: px(s, "radius-away-card"),
        pad_away_card: px(s, "pad-away-card"),
        gap_away_card: px(s, "gap-away-card"),
        gap_away_card_head: px(s, "gap-away-card-head"),
        text_away_card_title: px(s, "text-away-card-title"),
        weight_away_card_title: num(s, "weight-away-card-title"),
        text_away_card_summary: px(s, "text-away-card-summary"),
        pad_sidebar_header_start: px(s, "pad-sidebar-header-start"),
        pad_sidebar_header_end: px(s, "pad-sidebar-header-end"),
        text_sidebar_title: px(s, "text-sidebar-title"),
        weight_sidebar_title: num(s, "weight-sidebar-title"),
        pad_sidebar_tools_side: px(s, "pad-sidebar-tools-side"),
        pad_sidebar_tools_bottom: px(s, "pad-sidebar-tools-bottom"),
        gap_sidebar_tools: px(s, "gap-sidebar-tools"),
        pad_sidebar_away: px(s, "pad-sidebar-away"),
        pad_chat_list: px(s, "pad-chat-list"),
        gap_chat_list: px(s, "gap-chat-list"),
        text_chat_list_empty: px(s, "text-chat-list-empty"),
        pad_team_list: px(s, "pad-team-list"),
        gap_team_list: px(s, "gap-team-list"),
        radius_team_row: px(s, "radius-team-row"),
        pad_team_row: px(s, "pad-team-row"),
        gap_team_row: px(s, "gap-team-row"),
        text_team_row: px(s, "text-team-row"),
        weight_team_row: num(s, "weight-team-row"),
        pad_sidebar_section: px(s, "pad-sidebar-section"),
        text_sidebar_section: px(s, "text-sidebar-section"),
        radius_menu_back_row: px(s, "radius-menu-back-row"),
        pad_menu_back_row: px(s, "pad-menu-back-row"),
        gap_menu_back_row: px(s, "gap-menu-back-row"),
        text_menu_back_row: px(s, "text-menu-back-row"),
        pad_sort_choices: px(s, "pad-sort-choices"),
        text_sort_choices: px(s, "text-sort-choices"),
        radius_section_head: px(s, "radius-section-head"),
        pad_section_head: px(s, "pad-section-head"),
        gap_section_head: px(s, "gap-section-head"),
        text_section_head: px(s, "text-section-head"),
        weight_section_head: num(s, "weight-section-head"),
        radius_section_head_dot: px(s, "radius-section-head-dot"),
        gap_section_dialog: px(s, "gap-section-dialog"),
        gap_section_dialog_buttons: px(s, "gap-section-dialog-buttons"),
        gap_leave_channel: px(s, "gap-leave-channel"),
        text_leave_channel: px(s, "text-leave-channel"),
        gap_leave_channel_buttons: px(s, "gap-leave-channel-buttons"),
        radius_quick_count: px(s, "radius-quick-count"),
        text_quick_count: px(s, "text-quick-count"),
        weight_quick_count_strong: num(s, "weight-quick-count-strong"),
        weight_quick_count: num(s, "weight-quick-count"),
        radius_quick_row: px(s, "radius-quick-row"),
        text_quick_row: px(s, "text-quick-row"),
        weight_quick_row_strong: num(s, "weight-quick-row-strong"),
        weight_quick_row: num(s, "weight-quick-row"),
        radius_chat_tip: px(s, "radius-chat-tip"),
        elev_chat_tip: px(s, "elev-chat-tip"),
        pad_chat_tip: px(s, "pad-chat-tip"),
        gap_chat_tip: px(s, "gap-chat-tip"),
        text_chat_tip_title: px(s, "text-chat-tip-title"),
        weight_chat_tip_title: num(s, "weight-chat-tip-title"),
        gap_chat_tip_row: px(s, "gap-chat-tip-row"),
        text_chat_tip_kind: px(s, "text-chat-tip-kind"),
        radius_community_row: px(s, "radius-community-row"),
        pad_community_row: px(s, "pad-community-row"),
        gap_community_row: px(s, "gap-community-row"),
        text_community_row: px(s, "text-community-row"),
        radius_parity_notice: px(s, "radius-parity-notice"),
        pad_parity_notice_start: px(s, "pad-parity-notice-start"),
        pad_parity_notice_end: px(s, "pad-parity-notice-end"),
        gap_parity_notice: px(s, "gap-parity-notice"),
        text_parity_notice: px(s, "text-parity-notice"),
        radius_meet_button: px(s, "radius-meet-button"),
        pad_meet_button: px(s, "pad-meet-button"),
        gap_meet_button: px(s, "gap-meet-button"),
        text_meet_button: px(s, "text-meet-button"),
        radius_join_button: px(s, "radius-join-button"),
        text_join_button: px(s, "text-join-button"),
        weight_join_button: num(s, "weight-join-button"),
        gap_teams_button_row: px(s, "gap-teams-button-row"),
        radius_member_line: px(s, "radius-member-line"),
        pad_member_line: px(s, "pad-member-line"),
        gap_member_line: px(s, "gap-member-line"),
        radius_member_check: px(s, "radius-member-check"),
        radius_member_icon: px(s, "radius-member-icon"),
        text_member_name: px(s, "text-member-name"),
        text_member_detail: px(s, "text-member-detail"),
        pad_teams_dialog_body: px(s, "pad-teams-dialog-body"),
        gap_teams_confirm: px(s, "gap-teams-confirm"),
        text_teams_confirm: px(s, "text-teams-confirm"),
        gap_teams_join: px(s, "gap-teams-join"),
        text_teams_join_info: px(s, "text-teams-join-info"),
        gap_teams_new_channel: px(s, "gap-teams-new-channel"),
        text_teams_dialog_label: px(s, "text-teams-dialog-label"),
        text_teams_dialog_hint: px(s, "text-teams-dialog-hint"),
        gap_teams_new_channel_layout: px(s, "gap-teams-new-channel-layout"),
        gap_teams_new_channel_people: px(s, "gap-teams-new-channel-people"),
        gap_teams_edit_channel: px(s, "gap-teams-edit-channel"),
        gap_teams_perm_row: px(s, "gap-teams-perm-row"),
        text_teams_perm_row: px(s, "text-teams-perm-row"),
        gap_teams_moderation: px(s, "gap-teams-moderation"),
        gap_teams_members: px(s, "gap-teams-members"),
        text_teams_dialog_note: px(s, "text-teams-dialog-note"),
        radius_teams_candidates: px(s, "radius-teams-candidates"),
        text_member_role: px(s, "text-member-role"),
        gap_teams_tags: px(s, "gap-teams-tags"),
        gap_teams_tags_new: px(s, "gap-teams-tags-new"),
        radius_tag_row: px(s, "radius-tag-row"),
        pad_tag_row_start: px(s, "pad-tag-row-start"),
        pad_tag_row_end: px(s, "pad-tag-row-end"),
        gap_tag_row: px(s, "gap-tag-row"),
        text_tag_name: px(s, "text-tag-name"),
        text_tag_count: px(s, "text-tag-count"),
        gap_teams_tags_people: px(s, "gap-teams-tags-people"),
        gap_teams_email: px(s, "gap-teams-email"),
        gap_teams_email_empty: px(s, "gap-teams-email-empty"),
        text_teams_email_intro: px(s, "text-teams-email-intro"),
        gap_teams_email_set: px(s, "gap-teams-email-set"),
        radius_teams_email_box: px(s, "radius-teams-email-box"),
        text_teams_email_address: px(s, "text-teams-email-address"),
        gap_teams_email_actions: px(s, "gap-teams-email-actions"),
        gap_teams_email_domains: px(s, "gap-teams-email-domains"),
        gap_teams_notify: px(s, "gap-teams-notify"),
        gap_teams_new_team: px(s, "gap-teams-new-team"),
        gap_teams_manage: px(s, "gap-teams-manage"),
        gap_teams_manage_list: px(s, "gap-teams-manage-list"),
        text_teams_dialog_section: px(s, "text-teams-dialog-section"),
        weight_teams_dialog_section: num(s, "weight-teams-dialog-section"),
        text_teams_team_code: px(s, "text-teams-team-code"),
        gap_teams_manage_code: px(s, "gap-teams-manage-code"),
        gap_teams_manage_more: px(s, "gap-teams-manage-more"),
        gap_teams_deleted: px(s, "gap-teams-deleted"),
        pad_deleted_row: px(s, "pad-deleted-row"),
        gap_deleted_row: px(s, "gap-deleted-row"),
        text_deleted_name: px(s, "text-deleted-name"),
        text_deleted_when: px(s, "text-deleted-when"),
        radius_forward_dialog: px(s, "radius-forward-dialog"),
        elev_forward_dialog: px(s, "elev-forward-dialog"),
        pad_forward_dialog: px(s, "pad-forward-dialog"),
        gap_forward_dialog: px(s, "gap-forward-dialog"),
        text_forward_title: px(s, "text-forward-title"),
        weight_forward_title: num(s, "weight-forward-title"),
        text_forward_label: px(s, "text-forward-label"),
        radius_forward_search_box: px(s, "radius-forward-search-box"),
        text_forward_search_input: px(s, "text-forward-search-input"),
        text_forward_search_hint: px(s, "text-forward-search-hint"),
        gap_forward_chips: px(s, "gap-forward-chips"),
        radius_forward_chip: px(s, "radius-forward-chip"),
        text_forward_chip: px(s, "text-forward-chip"),
        text_forward_chip_remove: px(s, "text-forward-chip-remove"),
        radius_forward_result: px(s, "radius-forward-result"),
        pad_forward_result: px(s, "pad-forward-result"),
        gap_forward_result: px(s, "gap-forward-result"),
        text_forward_result_name: px(s, "text-forward-result-name"),
        text_forward_result_mark: px(s, "text-forward-result-mark"),
        radius_forward_preview: px(s, "radius-forward-preview"),
        pad_forward_preview: px(s, "pad-forward-preview"),
        gap_forward_preview: px(s, "gap-forward-preview"),
        text_forward_preview_author: px(s, "text-forward-preview-author"),
        weight_forward_preview_author: num(s, "weight-forward-preview-author"),
        text_forward_preview_text: px(s, "text-forward-preview-text"),
        radius_forward_note_box: px(s, "radius-forward-note-box"),
        text_forward_note_hint: px(s, "text-forward-note-hint"),
        gap_forward_buttons: px(s, "gap-forward-buttons"),
        radius_forward_cancel: px(s, "radius-forward-cancel"),
        text_forward_cancel: px(s, "text-forward-cancel"),
        radius_forward_send: px(s, "radius-forward-send"),
        text_forward_send: px(s, "text-forward-send"),
        weight_forward_send: num(s, "weight-forward-send"),
        radius_profile_card: px(s, "radius-profile-card"),
        elev_profile_card: px(s, "elev-profile-card"),
        pad_profile_card_header: px(s, "pad-profile-card-header"),
        gap_profile_card_header: px(s, "gap-profile-card-header"),
        gap_profile_card_name: px(s, "gap-profile-card-name"),
        text_profile_card_name: px(s, "text-profile-card-name"),
        weight_profile_card_name: num(s, "weight-profile-card-name"),
        text_profile_card_badge: px(s, "text-profile-card-badge"),
        text_profile_tab: px(s, "text-profile-tab"),
        weight_profile_tab_active: num(s, "weight-profile-tab-active"),
        weight_profile_tab: num(s, "weight-profile-tab"),
        radius_org_person: px(s, "radius-org-person"),
        pad_org_person_side: px(s, "pad-org-person-side"),
        pad_org_person_vertical: px(s, "pad-org-person-vertical"),
        gap_org_person: px(s, "gap-org-person"),
        text_org_person_name: px(s, "text-org-person-name"),
        weight_org_person_name: num(s, "weight-org-person-name"),
        radius_profile_modal: px(s, "radius-profile-modal"),
        pad_profile_modal_header: px(s, "pad-profile-modal-header"),
        pad_profile_modal_header_end: px(s, "pad-profile-modal-header-end"),
        gap_profile_modal_header: px(s, "gap-profile-modal-header"),
        gap_profile_modal_name: px(s, "gap-profile-modal-name"),
        text_profile_modal_name: px(s, "text-profile-modal-name"),
        weight_profile_modal_name: num(s, "weight-profile-modal-name"),
        pad_profile_modal_tabs: px(s, "pad-profile-modal-tabs"),
        gap_profile_modal_tabs: px(s, "gap-profile-modal-tabs"),
        pad_profile_modal_fields: px(s, "pad-profile-modal-fields"),
        gap_profile_modal_fields: px(s, "gap-profile-modal-fields"),
        pad_org_bar_start: px(s, "pad-org-bar-start"),
        pad_org_bar_top: px(s, "pad-org-bar-top"),
        pad_org_bar_bottom: px(s, "pad-org-bar-bottom"),
        gap_org_bar: px(s, "gap-org-bar"),
        pad_org_chart: px(s, "pad-org-chart"),
        text_org_loading: px(s, "text-org-loading"),
        radius_org_focus_card: px(s, "radius-org-focus-card"),
        pad_org_focus_card: px(s, "pad-org-focus-card"),
        gap_org_focus_card: px(s, "gap-org-focus-card"),
        gap_org_focus_header: px(s, "gap-org-focus-header"),
        gap_org_focus_name: px(s, "gap-org-focus-name"),
        text_org_focus_name: px(s, "text-org-focus-name"),
        weight_org_focus_name: num(s, "weight-org-focus-name"),
        text_org_focus_location: px(s, "text-org-focus-location"),
        gap_org_focus_actions: px(s, "gap-org-focus-actions"),
        radius_org_view_profile: px(s, "radius-org-view-profile"),
        pad_org_view_profile: px(s, "pad-org-view-profile"),
        gap_org_view_profile: px(s, "gap-org-view-profile"),
        text_org_view_profile: px(s, "text-org-view-profile"),
        weight_org_view_profile: num(s, "weight-org-view-profile"),
        text_org_reports_count: px(s, "text-org-reports-count"),
        gap_org_reports_head: px(s, "gap-org-reports-head"),
        pad_org_reports_head_bottom: px(s, "pad-org-reports-head-bottom"),
        text_org_reports_label: px(s, "text-org-reports-label"),
        text_org_reports_name: px(s, "text-org-reports-name"),
        weight_org_reports_name: num(s, "weight-org-reports-name"),
        radius_action_icon: px(s, "radius-action-icon"),
        radius_profile_tip: px(s, "radius-profile-tip"),
        text_profile_tip: px(s, "text-profile-tip"),
        gap_profile_actions: px(s, "gap-profile-actions"),
        gap_info_row: px(s, "gap-info-row"),
        text_info_label: px(s, "text-info-label"),
        text_info_value: px(s, "text-info-value"),
        radius_round_icon: px(s, "radius-round-icon"),
        gap_profile_body: px(s, "gap-profile-body"),
        radius_profile_ooo: px(s, "radius-profile-ooo"),
        text_profile_ooo: px(s, "text-profile-ooo"),
        weight_profile_ooo: num(s, "weight-profile-ooo"),
        radius_profile_quick: px(s, "radius-profile-quick"),
        pad_profile_quick_start: px(s, "pad-profile-quick-start"),
        pad_profile_quick_end: px(s, "pad-profile-quick-end"),
        pad_profile_quick_vertical: px(s, "pad-profile-quick-vertical"),
        gap_profile_quick: px(s, "gap-profile-quick"),
        text_profile_quick_input: px(s, "text-profile-quick-input"),
        text_profile_quick_hint: px(s, "text-profile-quick-hint"),
        text_profile_note: px(s, "text-profile-note"),
        radius_profile_status: px(s, "radius-profile-status"),
        pad_profile_status_row: px(s, "pad-profile-status-row"),
        gap_profile_status_row: px(s, "gap-profile-status-row"),
        radius_profile_status_dot: px(s, "radius-profile-status-dot"),
        gap_profile_status_text: px(s, "gap-profile-status-text"),
        text_profile_status_presence: px(s, "text-profile-status-presence"),
        weight_profile_status_presence: num(s, "weight-profile-status-presence"),
        text_profile_status_hours: px(s, "text-profile-status-hours"),
        pad_profile_status_time: px(s, "pad-profile-status-time"),
        gap_profile_status_time: px(s, "gap-profile-status-time"),
        text_profile_status_time: px(s, "text-profile-status-time"),
        gap_profile_contact: px(s, "gap-profile-contact"),
        gap_profile_heading: px(s, "gap-profile-heading"),
        text_profile_heading: px(s, "text-profile-heading"),
        weight_profile_heading: num(s, "weight-profile-heading"),
        radius_profile_contact_row: px(s, "radius-profile-contact-row"),
        pad_profile_contact_row: px(s, "pad-profile-contact-row"),
        gap_profile_contact_row: px(s, "gap-profile-contact-row"),
        text_profile_contact_row: px(s, "text-profile-contact-row"),
        text_profile_show_more: px(s, "text-profile-show-more"),
        gap_profile_org: px(s, "gap-profile-org"),
        gap_profile_reports: px(s, "gap-profile-reports"),
        gap_profile_manager: px(s, "gap-profile-manager"),
        text_profile_manager_label: px(s, "text-profile-manager-label"),
        text_profile_manager_name: px(s, "text-profile-manager-name"),
        weight_profile_manager_name: num(s, "weight-profile-manager-name"),
        text_profile_show_org: px(s, "text-profile-show-org"),
        radius_teams_channel_row: px(s, "radius-teams-channel-row"),
        pad_teams_channel_row_start: px(s, "pad-teams-channel-row-start"),
        pad_teams_channel_row_end: px(s, "pad-teams-channel-row-end"),
        gap_teams_channel_row: px(s, "gap-teams-channel-row"),
        text_teams_channel_row: px(s, "text-teams-channel-row"),
        radius_teams_team_head: px(s, "radius-teams-team-head"),
        pad_teams_team_head_start: px(s, "pad-teams-team-head-start"),
        pad_teams_team_head_end: px(s, "pad-teams-team-head-end"),
        gap_teams_team_head: px(s, "gap-teams-team-head"),
        gap_teams_team_head_text: px(s, "gap-teams-team-head-text"),
        gap_teams_team_head_name: px(s, "gap-teams-team-head-name"),
        text_teams_team_head_name: px(s, "text-teams-team-head-name"),
        weight_teams_team_head_name: num(s, "weight-teams-team-head-name"),
        text_teams_team_head_meta: px(s, "text-teams-team-head-meta"),
        text_teams_tab: px(s, "text-teams-tab"),
        weight_teams_tab_active: num(s, "weight-teams-tab-active"),
        weight_teams_tab: num(s, "weight-teams-tab"),
        radius_teams_tab_underline: px(s, "radius-teams-tab-underline"),
        pad_teams_discover: px(s, "pad-teams-discover"),
        gap_teams_discover: px(s, "gap-teams-discover"),
        gap_teams_discover_head: px(s, "gap-teams-discover-head"),
        gap_teams_discover_list: px(s, "gap-teams-discover-list"),
        radius_teams_discover_card: px(s, "radius-teams-discover-card"),
        pad_teams_discover_card: px(s, "pad-teams-discover-card"),
        gap_teams_discover_card: px(s, "gap-teams-discover-card"),
        text_teams_discover_name: px(s, "text-teams-discover-name"),
        weight_teams_discover_name: num(s, "weight-teams-discover-name"),
        text_teams_discover_desc: px(s, "text-teams-discover-desc"),
        pad_teams_pending: px(s, "pad-teams-pending"),
        gap_teams_pending: px(s, "gap-teams-pending"),
        radius_teams_request_card: px(s, "radius-teams-request-card"),
        pad_teams_request_card: px(s, "pad-teams-request-card"),
        gap_teams_request_card: px(s, "gap-teams-request-card"),
        text_teams_request_name: px(s, "text-teams-request-name"),
        weight_teams_request_name: num(s, "weight-teams-request-name"),
        text_teams_request_note: px(s, "text-teams-request-note"),
        pad_teams_analytics: px(s, "pad-teams-analytics"),
        gap_teams_analytics: px(s, "gap-teams-analytics"),
        radius_teams_stat: px(s, "radius-teams-stat"),
        pad_teams_stat_side: px(s, "pad-teams-stat-side"),
        text_teams_stat_label: px(s, "text-teams-stat-label"),
        text_teams_stat_value: px(s, "text-teams-stat-value"),
        weight_teams_stat_value: num(s, "weight-teams-stat-value"),
        pad_teams_communities: px(s, "pad-teams-communities"),
        gap_teams_communities: px(s, "gap-teams-communities"),
        gap_teams_communities_list: px(s, "gap-teams-communities-list"),
        radius_teams_community_card: px(s, "radius-teams-community-card"),
        pad_teams_community_card: px(s, "pad-teams-community-card"),
        gap_teams_community_card: px(s, "gap-teams-community-card"),
        text_teams_community_name: px(s, "text-teams-community-name"),
        weight_teams_community_name: num(s, "weight-teams-community-name"),
        text_teams_community_meta: px(s, "text-teams-community-meta"),
        gap_teams_community_back: px(s, "gap-teams-community-back"),
        text_teams_community_title: px(s, "text-teams-community-title"),
        weight_teams_community_title: num(s, "weight-teams-community-title"),
        text_teams_community_note: px(s, "text-teams-community-note"),
        gap_teams_posts: px(s, "gap-teams-posts"),
        radius_teams_post: px(s, "radius-teams-post"),
        text_teams_post_sender: px(s, "text-teams-post-sender"),
        weight_teams_post_sender: num(s, "weight-teams-post-sender"),
        text_teams_post_time: px(s, "text-teams-post-time"),
        text_teams_post_text: px(s, "text-teams-post-text"),
        text_teams_post_likes: px(s, "text-teams-post-likes"),
        pad_teams_page_side: px(s, "pad-teams-page-side"),
        gap_teams_header: px(s, "gap-teams-header"),
        text_teams_header_title: px(s, "text-teams-header-title"),
        weight_teams_header_title: num(s, "weight-teams-header-title"),
        pad_teams_tabs_start: px(s, "pad-teams-tabs-start"),
        gap_teams_tabs: px(s, "gap-teams-tabs"),
        pad_teams_banner_start: px(s, "pad-teams-banner-start"),
        pad_teams_banner_end: px(s, "pad-teams-banner-end"),
        gap_teams_banner: px(s, "gap-teams-banner"),
        text_teams_banner: px(s, "text-teams-banner"),
        text_teams_notice: px(s, "text-teams-notice"),
        gap_teams_toolbar: px(s, "gap-teams-toolbar"),
        pad_teams_list: px(s, "pad-teams-list"),
        gap_teams_list: px(s, "gap-teams-list"),
        pad_teams_menu: px(s, "pad-teams-menu"),
        radius_storyline_button: px(s, "radius-storyline-button"),
        text_storyline_button: px(s, "text-storyline-button"),
        radius_storyline_tip: px(s, "radius-storyline-tip"),
        text_storyline_tip: px(s, "text-storyline-tip"),
        text_storyline_count: px(s, "text-storyline-count"),
        pad_storyline_page: px(s, "pad-storyline-page"),
        gap_storyline_page: px(s, "gap-storyline-page"),
        pad_storyline_card: px(s, "pad-storyline-card"),
        gap_storyline_card: px(s, "gap-storyline-card"),
        gap_storyline_card_text: px(s, "gap-storyline-card-text"),
        text_storyline_name: px(s, "text-storyline-name"),
        weight_storyline_name: num(s, "weight-storyline-name"),
        gap_storyline_counts: px(s, "gap-storyline-counts"),
        pad_storyline_compose: px(s, "pad-storyline-compose"),
        gap_storyline_compose: px(s, "gap-storyline-compose"),
        gap_storyline_compose_row: px(s, "gap-storyline-compose-row"),
        text_storyline_note: px(s, "text-storyline-note"),
        gap_storyline_posts: px(s, "gap-storyline-posts"),
        text_storyline_loading: px(s, "text-storyline-loading"),
        text_storyline_heading: px(s, "text-storyline-heading"),
        text_storyline_empty: px(s, "text-storyline-empty"),
        gap_tab_dialog: px(s, "gap-tab-dialog"),
        text_tab_dialog_title: px(s, "text-tab-dialog-title"),
        weight_tab_dialog_title: num(s, "weight-tab-dialog-title"),
        text_tab_dialog_note: px(s, "text-tab-dialog-note"),
        gap_tab_add_kind: px(s, "gap-tab-add-kind"),
        radius_tab_app_list: px(s, "radius-tab-app-list"),
        text_tab_app_name: px(s, "text-tab-app-name"),
        text_tab_apps_empty: px(s, "text-tab-apps-empty"),
        text_tab_field_label: px(s, "text-tab-field-label"),
        radius_tab_field: px(s, "radius-tab-field"),
        text_tab_field_input: px(s, "text-tab-field-input"),
        text_tab_field_error: px(s, "text-tab-field-error"),
        gap_tab_dialog_buttons: px(s, "gap-tab-dialog-buttons"),
        gap_tab_chip: px(s, "gap-tab-chip"),
        text_tab_chip: px(s, "text-tab-chip"),
        pad_tab_menu: px(s, "pad-tab-menu"),
        radius_participants_panel: px(s, "radius-participants-panel"),
        elev_participants_panel: px(s, "elev-participants-panel"),
        pad_participants_panel: px(s, "pad-participants-panel"),
        gap_participants_panel: px(s, "gap-participants-panel"),
        text_participants_title: px(s, "text-participants-title"),
        weight_participants_title: num(s, "weight-participants-title"),
        gap_participants_add: px(s, "gap-participants-add"),
        radius_participants_search: px(s, "radius-participants-search"),
        text_participants_search: px(s, "text-participants-search"),
        pad_participants_days_start: px(s, "pad-participants-days-start"),
        gap_participants_days: px(s, "gap-participants-days"),
        radius_participants_row: px(s, "radius-participants-row"),
        pad_participants_row_start: px(s, "pad-participants-row-start"),
        gap_participants_row: px(s, "gap-participants-row"),
        text_participants_name: px(s, "text-participants-name"),
        text_participants_subtitle: px(s, "text-participants-subtitle"),
        gap_participants_list: px(s, "gap-participants-list"),
        gap_participants_photo_row: px(s, "gap-participants-photo-row"),
        radius_participants_button: px(s, "radius-participants-button"),
        text_participants_button: px(s, "text-participants-button"),
        weight_participants_button: num(s, "weight-participants-button"),
        pad_participants_row_end_leave: px(s, "pad-participants-row-end-leave"),
        gap_participants_leave: px(s, "gap-participants-leave"),
        text_participants_leave_body: px(s, "text-participants-leave-body"),
        gap_participants_leave_buttons: px(s, "gap-participants-leave-buttons"),
        pad_new_chat_title_start: px(s, "pad-new-chat-title-start"),
        pad_new_chat_title_end: px(s, "pad-new-chat-title-end"),
        text_new_chat_title: px(s, "text-new-chat-title"),
        weight_new_chat_title: num(s, "weight-new-chat-title"),
        text_new_chat_to_label: px(s, "text-new-chat-to-label"),
        radius_new_chat_chip: px(s, "radius-new-chat-chip"),
        text_new_chat_chip: px(s, "text-new-chat-chip"),
        text_new_chat_chip_remove: px(s, "text-new-chat-chip-remove"),
        text_new_chat_to_input: px(s, "text-new-chat-to-input"),
        pad_new_chat_name_side: px(s, "pad-new-chat-name-side"),
        pad_new_chat_name_vertical: px(s, "pad-new-chat-name-vertical"),
        radius_new_chat_name: px(s, "radius-new-chat-name"),
        text_new_chat_name: px(s, "text-new-chat-name"),
        text_new_chat_hint: px(s, "text-new-chat-hint"),
        pad_new_chat_results: px(s, "pad-new-chat-results"),
        radius_new_chat_result: px(s, "radius-new-chat-result"),
        pad_new_chat_result_start: px(s, "pad-new-chat-result-start"),
        gap_new_chat_result: px(s, "gap-new-chat-result"),
        text_new_chat_result_name: px(s, "text-new-chat-result-name"),
        text_new_chat_result_subtitle: px(s, "text-new-chat-result-subtitle"),
        pad_new_chat_compose: px(s, "pad-new-chat-compose"),
        gap_new_chat_compose: px(s, "gap-new-chat-compose"),
        radius_new_chat_message: px(s, "radius-new-chat-message"),
        text_new_chat_message: px(s, "text-new-chat-message"),
        radius_new_chat_send: px(s, "radius-new-chat-send"),
        text_new_chat_send: px(s, "text-new-chat-send"),
        pad_details_title_start: px(s, "pad-details-title-start"),
        pad_details_title_end: px(s, "pad-details-title-end"),
        text_details_title: px(s, "text-details-title"),
        weight_details_title: num(s, "weight-details-title"),
        pad_details_subtitle_side: px(s, "pad-details-subtitle-side"),
        text_details_subtitle: px(s, "text-details-subtitle"),
        pad_details_entries_side: px(s, "pad-details-entries-side"),
        text_details_section: px(s, "text-details-section"),
        text_details_empty: px(s, "text-details-empty"),
        pad_details_shared_side: px(s, "pad-details-shared-side"),
        text_details_shared: px(s, "text-details-shared"),
        weight_details_shared: num(s, "weight-details-shared"),
        text_details_see_all: px(s, "text-details-see-all"),
        pad_details_none_start: px(s, "pad-details-none-start"),
        text_details_none: px(s, "text-details-none"),
        pad_chat_note_side: px(s, "pad-chat-note-side"),
        gap_chat_note: px(s, "gap-chat-note"),
        text_chat_note_title: px(s, "text-chat-note-title"),
        weight_chat_note_title: num(s, "weight-chat-note-title"),
        text_chat_note_hint: px(s, "text-chat-note-hint"),
        radius_chat_note_box: px(s, "radius-chat-note-box"),
        text_chat_note_input: px(s, "text-chat-note-input"),
        pad_reader_bar_start: px(s, "pad-reader-bar-start"),
        pad_reader_bar_end: px(s, "pad-reader-bar-end"),
        gap_reader_bar: px(s, "gap-reader-bar"),
        text_reader_title: px(s, "text-reader-title"),
        weight_reader_title: num(s, "weight-reader-title"),
        pad_reader_page_top: px(s, "pad-reader-page-top"),
        pad_reader_page_bottom: px(s, "pad-reader-page-bottom"),
        pad_reader_page_min: px(s, "pad-reader-page-min"),
        size_reader_column: px(s, "size-reader-column"),
        gap_reader_page: px(s, "gap-reader-page"),
        text_reader_meta: px(s, "text-reader-meta"),
        pad_shared_row_start: px(s, "pad-shared-row-start"),
        pad_shared_row_end_compact: px(s, "pad-shared-row-end-compact"),
        pad_shared_row_end: px(s, "pad-shared-row-end"),
        gap_shared_row: px(s, "gap-shared-row"),
        radius_shared_ext_tile: px(s, "radius-shared-ext-tile"),
        text_shared_ext: px(s, "text-shared-ext"),
        weight_shared_ext: num(s, "weight-shared-ext"),
        text_shared_name: px(s, "text-shared-name"),
        text_shared_meta: px(s, "text-shared-meta"),
        text_shared_column: px(s, "text-shared-column"),
        radius_shared_button: px(s, "radius-shared-button"),
        text_shared_button: px(s, "text-shared-button"),
        pad_shared_page_side: px(s, "pad-shared-page-side"),
        pad_shared_page_top: px(s, "pad-shared-page-top"),
        gap_shared_page: px(s, "gap-shared-page"),
        gap_shared_toolbar: px(s, "gap-shared-toolbar"),
        radius_shared_keyword: px(s, "radius-shared-keyword"),
        text_shared_keyword: px(s, "text-shared-keyword"),
        weight_shared_button: num(s, "weight-shared-button"),
        text_shared_note: px(s, "text-shared-note"),
        pad_shared_head_start: px(s, "pad-shared-head-start"),
        pad_shared_head_end: px(s, "pad-shared-head-end"),
        gap_shared_head: px(s, "gap-shared-head"),
        text_shared_head: px(s, "text-shared-head"),
        weight_shared_head: num(s, "weight-shared-head"),
        text_shared_empty: px(s, "text-shared-empty"),
        radius_shared_menu: px(s, "radius-shared-menu"),
        elev_shared_menu: px(s, "elev-shared-menu"),
        pad_shared_menu: px(s, "pad-shared-menu"),
        gap_shared_prompt: px(s, "gap-shared-prompt"),
        text_shared_prompt_title: px(s, "text-shared-prompt-title"),
        weight_shared_prompt_title: num(s, "weight-shared-prompt-title"),
        text_shared_prompt_note: px(s, "text-shared-prompt-note"),
        text_shared_prompt_label: px(s, "text-shared-prompt-label"),
        radius_shared_prompt_field: px(s, "radius-shared-prompt-field"),
        text_shared_prompt_input: px(s, "text-shared-prompt-input"),
        text_shared_prompt_error: px(s, "text-shared-prompt-error"),
        gap_shared_prompt_buttons: px(s, "gap-shared-prompt-buttons"),
        radius_shared_prompt_button: px(s, "radius-shared-prompt-button"),
        text_shared_prompt_button: px(s, "text-shared-prompt-button"),
        weight_shared_prompt_button: num(s, "weight-shared-prompt-button"),
        radius_media_link_card: px(s, "radius-media-link-card"),
        pad_media_link_card: px(s, "pad-media-link-card"),
        gap_media_link_card: px(s, "gap-media-link-card"),
        text_media_link_url: px(s, "text-media-link-url"),
        text_media_link_title: px(s, "text-media-link-title"),
        weight_media_link_title: num(s, "weight-media-link-title"),
        text_media_link_description: px(s, "text-media-link-description"),
        text_media_viewer_message: px(s, "text-media-viewer-message"),
        pad_media_viewer_bar_start: px(s, "pad-media-viewer-bar-start"),
        pad_media_viewer_bar_end: px(s, "pad-media-viewer-bar-end"),
        gap_media_viewer_bar: px(s, "gap-media-viewer-bar"),
        text_media_viewer_title: px(s, "text-media-viewer-title"),
        weight_media_viewer_title: num(s, "weight-media-viewer-title"),
        text_media_viewer_count: px(s, "text-media-viewer-count"),
        text_media_viewer_zoom: px(s, "text-media-viewer-zoom"),
        radius_media_viewer_arrow: px(s, "radius-media-viewer-arrow"),
        radius_media_viewer_status: px(s, "radius-media-viewer-status"),
        text_media_viewer_status: px(s, "text-media-viewer-status"),
        size_look_sheet: px(s, "size-look-sheet"),
        pad_look_sheet: px(s, "pad-look-sheet"),
        gap_look_sheet: px(s, "gap-look-sheet"),
        elev_look_sheet: px(s, "elev-look-sheet"),
        text_look_sheet_title: px(s, "text-look-sheet-title"),
        weight_look_sheet_title: num(s, "weight-look-sheet-title"),
        gap_look_status: px(s, "gap-look-status"),
        gap_look_group: px(s, "gap-look-group"),
        text_look_group: px(s, "text-look-group"),
        weight_look_group: num(s, "weight-look-group"),
        size_look_row_label: px(s, "size-look-row-label"),
        gap_look_row: px(s, "gap-look-row"),
        text_look_row_label: px(s, "text-look-row-label"),
        radius_look_segment: px(s, "radius-look-segment"),
        pad_look_segment: px(s, "pad-look-segment"),
        text_look_segment: px(s, "text-look-segment"),
        line_card: px(s, "line-card"),
        line_bubble: px(s, "line-bubble"),
        line_menu: px(s, "line-menu"),
        line_dialog: px(s, "line-dialog"),
        line_composer: px(s, "line-composer"),
        radius_cal_event: px(s, "radius-cal-event"),
        pad_cal_event_start: px(s, "pad-cal-event-start"),
        pad_cal_event_end: px(s, "pad-cal-event-end"),
        pad_cal_event_top: px(s, "pad-cal-event-top"),
        pad_cal_event_top_compact: px(s, "pad-cal-event-top-compact"),
        gap_cal_event: px(s, "gap-cal-event"),
        text_cal_event_title: px(s, "text-cal-event-title"),
        weight_cal_event_title: num(s, "weight-cal-event-title"),
        text_cal_event_detail: px(s, "text-cal-event-detail"),
        gap_cal_event_icons: px(s, "gap-cal-event-icons"),
        pad_cal_event_icons_top: px(s, "pad-cal-event-icons-top"),
        pad_cal_event_icons_top_compact: px(s, "pad-cal-event-icons-top-compact"),
        text_cal_grid_zone_title: px(s, "text-cal-grid-zone-title"),
        gap_cal_day_head: px(s, "gap-cal-day-head"),
        text_cal_day_head_name: px(s, "text-cal-day-head-name"),
        radius_cal_today_marker: px(s, "radius-cal-today-marker"),
        weight_cal_day_head_number: num(s, "weight-cal-day-head-number"),
        weight_cal_day_head_today: num(s, "weight-cal-day-head-today"),
        text_cal_day_head_number: px(s, "text-cal-day-head-number"),
        text_cal_hour_label: px(s, "text-cal-hour-label"),
        radius_cal_ghost: px(s, "radius-cal-ghost"),
        weight_cal_ghost_time: num(s, "weight-cal-ghost-time"),
        text_cal_ghost_time: px(s, "text-cal-ghost-time"),
        radius_cal_now_dot: px(s, "radius-cal-now-dot"),
        radius_cal_empty: px(s, "radius-cal-empty"),
        text_cal_month_head_day: px(s, "text-cal-month-head-day"),
        text_cal_month_week_number: px(s, "text-cal-month-week-number"),
        pad_cal_month_cell: px(s, "pad-cal-month-cell"),
        gap_cal_month_cell: px(s, "gap-cal-month-cell"),
        radius_cal_month_today: px(s, "radius-cal-month-today"),
        weight_cal_month_day: num(s, "weight-cal-month-day"),
        weight_cal_month_today: num(s, "weight-cal-month-today"),
        text_cal_month_day_number: px(s, "text-cal-month-day-number"),
        radius_cal_month_dot: px(s, "radius-cal-month-dot"),
        text_cal_month_item: px(s, "text-cal-month-item"),
        weight_cal_month_more: num(s, "weight-cal-month-more"),
        text_cal_month_more: px(s, "text-cal-month-more"),
        pad_cal_mini: px(s, "pad-cal-mini"),
        gap_cal_mini_head: px(s, "gap-cal-mini-head"),
        weight_cal_mini_title: num(s, "weight-cal-mini-title"),
        text_cal_mini_title: px(s, "text-cal-mini-title"),
        text_cal_mini_weekday: px(s, "text-cal-mini-weekday"),
        text_cal_mini_week_number: px(s, "text-cal-mini-week-number"),
        radius_cal_mini_day: px(s, "radius-cal-mini-day"),
        text_cal_mini_day: px(s, "text-cal-mini-day"),
        pad_cal_pane_side: px(s, "pad-cal-pane-side"),
        gap_cal_list: px(s, "gap-cal-list"),
        gap_cal_list_head: px(s, "gap-cal-list-head"),
        text_cal_list_head: px(s, "text-cal-list-head"),
        text_cal_list_group: px(s, "text-cal-list-group"),
        pad_cal_pane_top: px(s, "pad-cal-pane-top"),
        gap_cal_pane: px(s, "gap-cal-pane"),
        gap_cal_pane_row: px(s, "gap-cal-pane-row"),
        text_cal_pane_label: px(s, "text-cal-pane-label"),
        gap_cal_pane_days: px(s, "gap-cal-pane-days"),
        text_cal_pane_days_count: px(s, "text-cal-pane-days-count"),
        pad_cal_toolbar_side: px(s, "pad-cal-toolbar-side"),
        pad_cal_toolbar_side_tight: px(s, "pad-cal-toolbar-side-tight"),
        gap_cal_toolbar: px(s, "gap-cal-toolbar"),
        gap_cal_toolbar_tight: px(s, "gap-cal-toolbar-tight"),
        gap_cal_title: px(s, "gap-cal-title"),
        weight_cal_title: num(s, "weight-cal-title"),
        text_cal_title: px(s, "text-cal-title"),
        text_cal_title_tight: px(s, "text-cal-title-tight"),
        text_cal_title_chevron: px(s, "text-cal-title-chevron"),
        text_cal_status: px(s, "text-cal-status"),
        gap_cal_toolbar_views: px(s, "gap-cal-toolbar-views"),
        pad_cal_menu: px(s, "pad-cal-menu"),
        pad_cal_banner_start: px(s, "pad-cal-banner-start"),
        pad_cal_banner_end: px(s, "pad-cal-banner-end"),
        gap_cal_banner: px(s, "gap-cal-banner"),
        weight_cal_banner: num(s, "weight-cal-banner"),
        text_cal_banner: px(s, "text-cal-banner"),
        radius_cal_banner_join: px(s, "radius-cal-banner-join"),
        weight_cal_banner_join: num(s, "weight-cal-banner-join"),
        text_cal_banner_join: px(s, "text-cal-banner-join"),
        pad_cal_range: px(s, "pad-cal-range"),
        weight_cal_range_title: num(s, "weight-cal-range-title"),
        text_cal_range_title: px(s, "text-cal-range-title"),
        text_cal_range_weekday: px(s, "text-cal-range-weekday"),
        radius_cal_range_day: px(s, "radius-cal-range-day"),
        text_cal_range_day: px(s, "text-cal-range-day"),
        text_cal_range_note: px(s, "text-cal-range-note"),
        pad_cal_filters: px(s, "pad-cal-filters"),
        gap_cal_filters: px(s, "gap-cal-filters"),
        weight_cal_filters_title: num(s, "weight-cal-filters-title"),
        text_cal_filters_title: px(s, "text-cal-filters-title"),
        text_cal_filters_group: px(s, "text-cal-filters-group"),
        pad_cal_saved_views: px(s, "pad-cal-saved-views"),
        gap_cal_saved_views: px(s, "gap-cal-saved-views"),
        text_cal_saved_views_title: px(s, "text-cal-saved-views-title"),
        text_cal_work_location_title: px(s, "text-cal-work-location-title"),
        gap_cal_prompt: px(s, "gap-cal-prompt"),
        weight_cal_dialog_title: num(s, "weight-cal-dialog-title"),
        text_cal_dialog_title: px(s, "text-cal-dialog-title"),
        text_cal_prompt_message: px(s, "text-cal-prompt-message"),
        gap_cal_prompt_label: px(s, "gap-cal-prompt-label"),
        text_cal_prompt_label: px(s, "text-cal-prompt-label"),
        text_cal_prompt_error: px(s, "text-cal-prompt-error"),
        gap_cal_prompt_buttons: px(s, "gap-cal-prompt-buttons"),
        gap_cal_meet_link: px(s, "gap-cal-meet-link"),
        text_cal_meet_link: px(s, "text-cal-meet-link"),
        gap_cal_meet_link_buttons: px(s, "gap-cal-meet-link-buttons"),
        pad_cal_settings: px(s, "pad-cal-settings"),
        gap_cal_settings: px(s, "gap-cal-settings"),
        text_cal_settings_label: px(s, "text-cal-settings-label"),
        gap_cal_settings_days: px(s, "gap-cal-settings-days"),
        gap_cal_settings_hours: px(s, "gap-cal-settings-hours"),
        text_cal_settings_to: px(s, "text-cal-settings-to"),
        gap_cal_settings_zone: px(s, "gap-cal-settings-zone"),
        text_cal_settings_zone: px(s, "text-cal-settings-zone"),
        text_cal_settings_error: px(s, "text-cal-settings-error"),
        gap_cal_settings_buttons: px(s, "gap-cal-settings-buttons"),
        pad_cal_share: px(s, "pad-cal-share"),
        gap_cal_share: px(s, "gap-cal-share"),
        text_cal_share_note: px(s, "text-cal-share-note"),
        gap_cal_share_list: px(s, "gap-cal-share-list"),
        gap_cal_share_person: px(s, "gap-cal-share-person"),
        gap_cal_share_person_row: px(s, "gap-cal-share-person-row"),
        text_cal_share_person: px(s, "text-cal-share-person"),
        gap_cal_share_roles: px(s, "gap-cal-share-roles"),
        gap_cal_actions: px(s, "gap-cal-actions"),
        gap_cal_actions_row: px(s, "gap-cal-actions-row"),
        gap_cal_actions_respond: px(s, "gap-cal-actions-respond"),
        gap_cal_summary: px(s, "gap-cal-summary"),
        gap_cal_summary_when: px(s, "gap-cal-summary-when"),
        text_cal_summary: px(s, "text-cal-summary"),
        gap_cal_peek: px(s, "gap-cal-peek"),
        gap_cal_peek_title: px(s, "gap-cal-peek-title"),
        weight_cal_peek_title: num(s, "weight-cal-peek-title"),
        text_cal_peek_title: px(s, "text-cal-peek-title"),
        pad_cal_full: px(s, "pad-cal-full"),
        gap_cal_full: px(s, "gap-cal-full"),
        weight_cal_full_title: num(s, "weight-cal-full-title"),
        text_cal_full_title: px(s, "text-cal-full-title"),
        gap_cal_full_body: px(s, "gap-cal-full-body"),
        text_cal_full_body: px(s, "text-cal-full-body"),
        gap_cal_full_section: px(s, "gap-cal-full-section"),
        weight_cal_full_heading: num(s, "weight-cal-full-heading"),
        text_cal_full_heading: px(s, "text-cal-full-heading"),
        gap_cal_full_list: px(s, "gap-cal-full-list"),
        gap_cal_full_row: px(s, "gap-cal-full-row"),
        radius_cal_response_dot: px(s, "radius-cal-response-dot"),
        text_cal_full_note: px(s, "text-cal-full-note"),
        radius_cal_attachment: px(s, "radius-cal-attachment"),
        pad_cal_attachment_start: px(s, "pad-cal-attachment-start"),
        gap_cal_attachment: px(s, "gap-cal-attachment"),
        radius_cal_scheduler: px(s, "radius-cal-scheduler"),
        text_cal_scheduler_hour: px(s, "text-cal-scheduler-hour"),
        text_cal_scheduler_name: px(s, "text-cal-scheduler-name"),
        text_cal_scheduler_note: px(s, "text-cal-scheduler-note"),
        radius_cal_scheduler_cell: px(s, "radius-cal-scheduler-cell"),
        radius_cal_scheduler_pick: px(s, "radius-cal-scheduler-pick"),
        gap_cal_labeled: px(s, "gap-cal-labeled"),
        text_cal_form_label: px(s, "text-cal-form-label"),
        text_cal_form_error: px(s, "text-cal-form-error"),
        gap_cal_stepper: px(s, "gap-cal-stepper"),
        text_cal_stepper_value: px(s, "text-cal-stepper-value"),
        gap_cal_repeat: px(s, "gap-cal-repeat"),
        text_cal_form_hint: px(s, "text-cal-form-hint"),
        gap_cal_repeat_row: px(s, "gap-cal-repeat-row"),
        text_cal_repeat_label: px(s, "text-cal-repeat-label"),
        gap_cal_repeat_days: px(s, "gap-cal-repeat-days"),
        radius_cal_rooms: px(s, "radius-cal-rooms"),
        pad_cal_rooms: px(s, "pad-cal-rooms"),
        gap_cal_rooms: px(s, "gap-cal-rooms"),
        gap_cal_rooms_lists: px(s, "gap-cal-rooms-lists"),
        text_cal_rooms_note: px(s, "text-cal-rooms-note"),
        radius_cal_room_row: px(s, "radius-cal-room-row"),
        pad_cal_room_row_side: px(s, "pad-cal-room-row-side"),
        gap_cal_room_row: px(s, "gap-cal-room-row"),
        text_cal_room_name: px(s, "text-cal-room-name"),
        text_cal_room_detail: px(s, "text-cal-room-detail"),
        weight_cal_room_status: num(s, "weight-cal-room-status"),
        text_cal_room_status: px(s, "text-cal-room-status"),
        pad_cal_form: px(s, "pad-cal-form"),
        gap_cal_form: px(s, "gap-cal-form"),
        gap_cal_form_head: px(s, "gap-cal-form-head"),
        weight_cal_form_title: num(s, "weight-cal-form-title"),
        text_cal_form_title: px(s, "text-cal-form-title"),
        radius_cal_form_error: px(s, "radius-cal-form-error"),
        pad_cal_form_error: px(s, "pad-cal-form-error"),
        pad_cal_form_error_side: px(s, "pad-cal-form-error-side"),
        text_cal_form_error_banner: px(s, "text-cal-form-error-banner"),
        gap_cal_form_checks: px(s, "gap-cal-form-checks"),
        gap_cal_form_buttons: px(s, "gap-cal-form-buttons"),
        gap_cal_sched: px(s, "gap-cal-sched"),
        gap_cal_sched_row: px(s, "gap-cal-sched-row"),
        text_cal_form_note: px(s, "text-cal-form-note"),
        gap_cal_sched_suggest: px(s, "gap-cal-sched-suggest"),
        radius_recording_menu: px(s, "radius-recording-menu"),
        elev_recording_menu: px(s, "elev-recording-menu"),
        text_recording_menu_item: px(s, "text-recording-menu-item"),
        radius_meeting_card: px(s, "radius-meeting-card"),
        pad_meeting_card: px(s, "pad-meeting-card"),
        pad_meeting_card_slim: px(s, "pad-meeting-card-slim"),
        gap_meeting_card: px(s, "gap-meeting-card"),
        gap_meeting_card_head: px(s, "gap-meeting-card-head"),
        radius_meeting_card_icon: px(s, "radius-meeting-card-icon"),
        gap_meeting_card_text: px(s, "gap-meeting-card-text"),
        text_meeting_card_title: px(s, "text-meeting-card-title"),
        text_meeting_card_title_slim: px(s, "text-meeting-card-title-slim"),
        weight_meeting_card_title: num(s, "weight-meeting-card-title"),
        text_meeting_card_detail: px(s, "text-meeting-card-detail"),
        gap_meeting_card_people: px(s, "gap-meeting-card-people"),
        text_meeting_card_more: px(s, "text-meeting-card-more"),
        gap_meeting_options_group: px(s, "gap-meeting-options-group"),
        text_meeting_options_heading: px(s, "text-meeting-options-heading"),
        weight_meeting_options_heading: num(s, "weight-meeting-options-heading"),
        gap_meeting_options: px(s, "gap-meeting-options"),
        text_meeting_options_note: px(s, "text-meeting-options-note"),
        radius_meeting_options_error: px(s, "radius-meeting-options-error"),
        text_meeting_options_error: px(s, "text-meeting-options-error"),
        text_meeting_options_hint: px(s, "text-meeting-options-hint"),
        gap_meeting_options_groups: px(s, "gap-meeting-options-groups"),
        gap_meeting_options_switches: px(s, "gap-meeting-options-switches"),
        gap_meeting_options_buttons: px(s, "gap-meeting-options-buttons"),
        pad_jump_date: px(s, "pad-jump-date"),
        gap_jump_date: px(s, "gap-jump-date"),
        text_jump_date_error: px(s, "text-jump-date-error"),
        gap_jump_date_shortcuts: px(s, "gap-jump-date-shortcuts"),
        gap_jump_date_buttons: px(s, "gap-jump-date-buttons"),
        radius_remind_panel: px(s, "radius-remind-panel"),
        elev_remind_panel: px(s, "elev-remind-panel"),
        pad_remind: px(s, "pad-remind"),
        gap_remind: px(s, "gap-remind"),
        gap_remind_head: px(s, "gap-remind-head"),
        weight_remind_title: num(s, "weight-remind-title"),
        text_remind_title: px(s, "text-remind-title"),
        gap_remind_list: px(s, "gap-remind-list"),
        text_remind_empty: px(s, "text-remind-empty"),
        radius_remind_row: px(s, "radius-remind-row"),
        pad_remind_row: px(s, "pad-remind-row"),
        gap_remind_row: px(s, "gap-remind-row"),
        gap_remind_row_text: px(s, "gap-remind-row-text"),
        text_remind_when: px(s, "text-remind-when"),
        text_remind_text: px(s, "text-remind-text"),
        text_remind_heading: px(s, "text-remind-heading"),
        weight_remind_heading: num(s, "weight-remind-heading"),
        radius_remind_snoozed: px(s, "radius-remind-snoozed"),
        text_remind_until: px(s, "text-remind-until"),
        pad_no_calendar: px(s, "pad-no-calendar"),
        gap_no_calendar: px(s, "gap-no-calendar"),
        text_no_calendar_title: px(s, "text-no-calendar-title"),
        weight_no_calendar_title: num(s, "weight-no-calendar-title"),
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
        ("text-nav-row", t.text_nav_row as i32),
        ("text-nav-row-hint", t.text_nav_row_hint as i32),
        ("text-nav-header", t.text_nav_header as i32),
        ("text-app-card-title", t.text_app_card_title as i32),
        ("text-app-card-developer", t.text_app_card_developer as i32),
        ("text-app-card-blurb", t.text_app_card_blurb as i32),
        ("text-app-card-meta", t.text_app_card_meta as i32),
        (
            "text-background-tile-name",
            t.text_background_tile_name as i32,
        ),
        (
            "text-background-tile-tip",
            t.text_background_tile_tip as i32,
        ),
        ("text-file-card-kind", t.text_file_card_kind as i32),
        ("text-attach-title", t.text_attach_title as i32),
        ("text-attach-note", t.text_attach_note as i32),
        ("text-loop-card-icon", t.text_loop_card_icon as i32),
        ("text-loop-card-action", t.text_loop_card_action as i32),
        ("text-loop-card-browser", t.text_loop_card_browser as i32),
        ("text-meet-card-join", t.text_meet_card_join as i32),
        ("text-card-fact-label", t.text_card_fact_label as i32),
        ("text-card-input-label", t.text_card_input_label as i32),
        ("text-card-choice", t.text_card_choice as i32),
        ("text-code-block", t.text_code_block as i32),
        ("text-code-copied", t.text_code_copied as i32),
        ("text-day-cell", t.text_day_cell as i32),
        ("text-time-option", t.text_time_option as i32),
        ("text-date-time-label", t.text_date_time_label as i32),
        ("text-date-time-value", t.text_date_time_value as i32),
        ("text-date-month", t.text_date_month as i32),
        ("text-date-weekday", t.text_date_weekday as i32),
        ("text-date-time-error", t.text_date_time_error as i32),
        ("text-delivery-tip", t.text_delivery_tip as i32),
        ("text-dial-key", t.text_dial_key as i32),
        ("text-dial-key-letters", t.text_dial_key_letters as i32),
        ("text-drop-zone", t.text_drop_zone as i32),
        ("text-emoji-cell", t.text_emoji_cell as i32),
        ("text-empty-state-title", t.text_empty_state_title as i32),
        (
            "text-empty-state-title-compact",
            t.text_empty_state_title_compact as i32,
        ),
        ("text-empty-state-help", t.text_empty_state_help as i32),
        (
            "text-empty-state-help-compact",
            t.text_empty_state_help_compact as i32,
        ),
        ("text-page-empty-title", t.text_page_empty_title as i32),
        ("text-page-empty-help", t.text_page_empty_help as i32),
        ("text-gif-tab", t.text_gif_tab as i32),
        ("text-gif-search", t.text_gif_search as i32),
        ("text-gif-status", t.text_gif_status as i32),
        ("text-gif-cell-title", t.text_gif_cell_title as i32),
        ("text-gif-credit", t.text_gif_credit as i32),
        ("text-fixed-line-editor", t.text_fixed_line_editor as i32),
        ("text-loop-header", t.text_loop_header as i32),
        ("text-loop-bullet", t.text_loop_bullet as i32),
        ("text-loop-add", t.text_loop_add as i32),
        ("text-loop-note", t.text_loop_note as i32),
        ("text-mention-input", t.text_mention_input as i32),
        ("text-mention-name", t.text_mention_name as i32),
        ("text-mention-detail", t.text_mention_detail as i32),
        ("text-mention-searching", t.text_mention_searching as i32),
        ("text-oof-notice-title", t.text_oof_notice_title as i32),
        ("text-oof-notice-note", t.text_oof_notice_note as i32),
        ("text-person-chip", t.text_person_chip as i32),
        ("text-person-chip-remove", t.text_person_chip_remove as i32),
        ("text-person-name", t.text_person_name as i32),
        ("text-person-detail", t.text_person_detail as i32),
        (
            "text-person-picker-label",
            t.text_person_picker_label as i32,
        ),
        (
            "text-person-picker-input",
            t.text_person_picker_input as i32,
        ),
        ("text-person-picker-note", t.text_person_picker_note as i32),
        (
            "text-person-picker-error",
            t.text_person_picker_error as i32,
        ),
        ("text-pinned-sender", t.text_pinned_sender as i32),
        ("text-pinned-preview", t.text_pinned_preview as i32),
        ("text-pinned-counter", t.text_pinned_counter as i32),
        ("text-reaction-search", t.text_reaction_search as i32),
        ("text-reaction-cell", t.text_reaction_cell as i32),
        ("text-reaction-empty", t.text_reaction_empty as i32),
        ("text-save-format-title", t.text_save_format_title as i32),
        ("text-save-format-file", t.text_save_format_file as i32),
        ("text-seen-by-title", t.text_seen_by_title as i32),
        ("text-seen-by-name", t.text_seen_by_name as i32),
        ("text-select-bar", t.text_select_bar as i32),
        ("text-select-bar-button", t.text_select_bar_button as i32),
        ("text-snippet-name", t.text_snippet_name as i32),
        ("text-snippet-preview", t.text_snippet_preview as i32),
        ("text-spell-empty", t.text_spell_empty as i32),
        ("text-choice-pill", t.text_choice_pill as i32),
        ("text-voice-clock", t.text_voice_clock as i32),
        ("text-voice-speed", t.text_voice_speed as i32),
        ("text-reply-bar-author", t.text_reply_bar_author as i32),
        ("text-reply-bar-preview", t.text_reply_bar_preview as i32),
        ("text-composer-subject", t.text_composer_subject as i32),
        ("text-composer-input", t.text_composer_input as i32),
        ("text-pending-chip-name", t.text_pending_chip_name as i32),
        (
            "text-pending-chip-detail",
            t.text_pending_chip_detail as i32,
        ),
        ("text-importance-tag", t.text_importance_tag as i32),
        ("text-importance-remove", t.text_importance_remove as i32),
        ("text-dictation-status", t.text_dictation_status as i32),
        ("text-dictation-clock", t.text_dictation_clock as i32),
        ("text-dictation-preview", t.text_dictation_preview as i32),
        (
            "text-dictation-uncertain",
            t.text_dictation_uncertain as i32,
        ),
        (
            "text-voice-recorder-status",
            t.text_voice_recorder_status as i32,
        ),
        (
            "text-voice-recorder-clock",
            t.text_voice_recorder_clock as i32,
        ),
        (
            "text-voice-recorder-position",
            t.text_voice_recorder_position as i32,
        ),
        ("text-apps-row-letter", t.text_apps_row_letter as i32),
        ("text-apps-row-title", t.text_apps_row_title as i32),
        ("text-apps-row-detail", t.text_apps_row_detail as i32),
        ("text-apps-row-hint", t.text_apps_row_hint as i32),
        ("text-apps-title", t.text_apps_title as i32),
        ("text-apps-status", t.text_apps_status as i32),
        ("text-apps-label", t.text_apps_label as i32),
        ("text-apps-heading", t.text_apps_heading as i32),
        ("text-apps-note", t.text_apps_note as i32),
        ("text-apps-card-name", t.text_apps_card_name as i32),
        ("text-format-button", t.text_format_button as i32),
        ("text-stepper-label", t.text_stepper_label as i32),
        ("text-stepper-value", t.text_stepper_value as i32),
        ("text-format-toggle", t.text_format_toggle as i32),
        (
            "text-format-preview-title",
            t.text_format_preview_title as i32,
        ),
        ("text-format-popup-label", t.text_format_popup_label as i32),
        ("text-format-insert", t.text_format_insert as i32),
        ("text-format-link-input", t.text_format_link_input as i32),
        ("text-format-link-hint", t.text_format_link_hint as i32),
        (
            "text-emoji-suggestion-glyph",
            t.text_emoji_suggestion_glyph as i32,
        ),
        (
            "text-emoji-suggestion-name",
            t.text_emoji_suggestion_name as i32,
        ),
        ("text-emoji-search", t.text_emoji_search as i32),
        ("text-emoji-tab", t.text_emoji_tab as i32),
        ("text-emoji-recent", t.text_emoji_recent as i32),
        ("text-emoji-skin-label", t.text_emoji_skin_label as i32),
        ("text-emoji-skin", t.text_emoji_skin as i32),
        (
            "text-composer-menu-title",
            t.text_composer_menu_title as i32,
        ),
        ("text-composer-menu-row", t.text_composer_menu_row as i32),
        ("text-send-option", t.text_send_option as i32),
        ("text-send-option-detail", t.text_send_option_detail as i32),
        ("text-quick-chip", t.text_quick_chip as i32),
        ("text-unit-step", t.text_unit_step as i32),
        ("text-schedule-title", t.text_schedule_title as i32),
        ("text-schedule-field", t.text_schedule_field as i32),
        ("text-schedule-error", t.text_schedule_error as i32),
        ("text-schedule-hint", t.text_schedule_hint as i32),
        ("text-schedule-button", t.text_schedule_button as i32),
        ("text-schedule-month", t.text_schedule_month as i32),
        ("text-schedule-weekday", t.text_schedule_weekday as i32),
        (
            "text-schedule-day-number",
            t.text_schedule_day_number as i32,
        ),
        ("text-schedule-note", t.text_schedule_note as i32),
        ("text-schedule-banner", t.text_schedule_banner as i32),
        ("text-scheduled-label", t.text_scheduled_label as i32),
        ("text-scheduled-text", t.text_scheduled_text as i32),
        ("text-remove-history", t.text_remove_history as i32),
        ("text-find-input", t.text_find_input as i32),
        ("text-find-count", t.text_find_count as i32),
        ("text-header-tab", t.text_header_tab as i32),
        ("text-rename-input", t.text_rename_input as i32),
        ("text-people-count", t.text_people_count as i32),
        ("text-chat-column-title", t.text_chat_column_title as i32),
        (
            "text-chat-column-title-closable",
            t.text_chat_column_title_closable as i32,
        ),
        ("text-jump-pill", t.text_jump_pill as i32),
        ("text-chat-unavailable", t.text_chat_unavailable as i32),
        ("text-history-pill", t.text_history_pill as i32),
        (
            "text-history-pill-action",
            t.text_history_pill_action as i32,
        ),
        ("text-chat-empty", t.text_chat_empty as i32),
        ("text-post-sender", t.text_post_sender as i32),
        ("text-post-time", t.text_post_time as i32),
        ("text-post-edited", t.text_post_edited as i32),
        ("text-image-overflow", t.text_image_overflow as i32),
        ("text-post-item", t.text_post_item as i32),
        ("text-day-line", t.text_day_line as i32),
        ("text-new-line", t.text_new_line as i32),
        ("text-system-line", t.text_system_line as i32),
        ("text-flat-time-tight", t.text_flat_time_tight as i32),
        ("text-flat-time", t.text_flat_time as i32),
        ("text-bubble-sender", t.text_bubble_sender as i32),
        ("text-bubble-time", t.text_bubble_time as i32),
        ("text-bubble-edited", t.text_bubble_edited as i32),
        ("text-importance", t.text_importance as i32),
        ("text-post-subject", t.text_post_subject as i32),
        ("text-bubble-subject", t.text_bubble_subject as i32),
        ("text-quote-time", t.text_quote_time as i32),
        ("text-quote-author", t.text_quote_author as i32),
        ("text-quote-text", t.text_quote_text as i32),
        ("text-deleted", t.text_deleted as i32),
        ("text-undo", t.text_undo as i32),
        ("text-translate-note", t.text_translate_note as i32),
        ("text-translate-link", t.text_translate_link as i32),
        ("text-failed-line", t.text_failed_line as i32),
        ("text-failed-action", t.text_failed_action as i32),
        ("text-reply-count", t.text_reply_count as i32),
        ("text-quick-reaction", t.text_quick_reaction as i32),
        ("text-receipt", t.text_receipt as i32),
        ("text-acked-by", t.text_acked_by as i32),
        ("text-receipt-count", t.text_receipt_count as i32),
        ("text-posts-link", t.text_posts_link as i32),
        ("text-announcement-chip", t.text_announcement_chip as i32),
        (
            "text-announcement-headline",
            t.text_announcement_headline as i32,
        ),
        ("text-divider", t.text_divider as i32),
        ("text-post-reply-arrow", t.text_post_reply_arrow as i32),
        ("text-post-reply", t.text_post_reply as i32),
        ("text-thread-title", t.text_thread_title as i32),
        ("text-thread-channel", t.text_thread_channel as i32),
        ("text-filter-row", t.text_filter_row as i32),
        ("text-filter-chip", t.text_filter_chip as i32),
        ("text-filter-chip-arrow", t.text_filter_chip_arrow as i32),
        ("text-filter-chip-clear", t.text_filter_chip_clear as i32),
        ("text-posts-empty", t.text_posts_empty as i32),
        ("text-reactor-name", t.text_reactor_name as i32),
        (
            "text-reaction-card-title",
            t.text_reaction_card_title as i32,
        ),
        ("text-toast-button", t.text_toast_button as i32),
        (
            "text-fixed-toast-reaction",
            t.text_fixed_toast_reaction as i32,
        ),
        ("text-toast-app", t.text_toast_app as i32),
        ("text-toast-title", t.text_toast_title as i32),
        ("text-toast-sender", t.text_toast_sender as i32),
        ("text-toast-body", t.text_toast_body as i32),
        ("text-toast-reply-hint", t.text_toast_reply_hint as i32),
        ("text-toast-menu", t.text_toast_menu as i32),
        (
            "text-settings-quick-reaction",
            t.text_settings_quick_reaction as i32,
        ),
        ("text-accounts-code", t.text_accounts_code as i32),
        ("text-preview-rail-label", t.text_preview_rail_label as i32),
        ("text-preview-rail-badge", t.text_preview_rail_badge as i32),
        (
            "text-preview-avatar-initials",
            t.text_preview_avatar_initials as i32,
        ),
        ("text-preview-chat-name", t.text_preview_chat_name as i32),
        ("text-preview-chat-badge", t.text_preview_chat_badge as i32),
        ("text-preview-search", t.text_preview_search as i32),
        ("text-preview-list-title", t.text_preview_list_title as i32),
        ("text-preview-chat-title", t.text_preview_chat_title as i32),
        ("text-preview-day", t.text_preview_day as i32),
        ("text-preview-bubble", t.text_preview_bubble as i32),
        ("text-preview-code", t.text_preview_code as i32),
        ("text-preview-box-hint", t.text_preview_box_hint as i32),
        ("text-preview-send", t.text_preview_send as i32),
        ("text-theme-editor-line", t.text_theme_editor_line as i32),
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
        ("radius-nav-row", t.radius_nav_row as i32),
        ("radius-nav-row-mark", t.radius_nav_row_mark as i32),
        ("radius-app-card", t.radius_app_card as i32),
        ("radius-background-tile", t.radius_background_tile as i32),
        (
            "radius-background-tile-image",
            t.radius_background_tile_image as i32,
        ),
        (
            "radius-background-tile-tip",
            t.radius_background_tile_tip as i32,
        ),
        ("radius-file-card", t.radius_file_card as i32),
        ("radius-file-card-kind", t.radius_file_card_kind as i32),
        ("radius-file-card-menu", t.radius_file_card_menu as i32),
        ("radius-attach-card", t.radius_attach_card as i32),
        ("radius-attach-card-icon", t.radius_attach_card_icon as i32),
        (
            "radius-attach-card-button",
            t.radius_attach_card_button as i32,
        ),
        ("radius-theme-swatch", t.radius_theme_swatch as i32),
        ("radius-card-view", t.radius_card_view as i32),
        ("radius-code-block", t.radius_code_block as i32),
        ("radius-code-button", t.radius_code_button as i32),
        ("radius-time-option", t.radius_time_option as i32),
        ("radius-date-time-box", t.radius_date_time_box as i32),
        ("radius-date-calendar", t.radius_date_calendar as i32),
        ("radius-date-times", t.radius_date_times as i32),
        ("radius-delivery-tip", t.radius_delivery_tip as i32),
        ("radius-dial-key", t.radius_dial_key as i32),
        ("radius-drop-zone-label", t.radius_drop_zone_label as i32),
        ("radius-emoji-cell", t.radius_emoji_cell as i32),
        ("radius-gif-picker", t.radius_gif_picker as i32),
        ("radius-gif-tab", t.radius_gif_tab as i32),
        ("radius-gif-search", t.radius_gif_search as i32),
        ("radius-gif-cell", t.radius_gif_cell as i32),
        ("radius-level-bar", t.radius_level_bar as i32),
        ("radius-line-image-frame", t.radius_line_image_frame as i32),
        (
            "radius-line-image-remove",
            t.radius_line_image_remove as i32,
        ),
        ("radius-loop-editor", t.radius_loop_editor as i32),
        ("radius-loop-header-icon", t.radius_loop_header_icon as i32),
        ("radius-mention-picker", t.radius_mention_picker as i32),
        ("radius-mention-row", t.radius_mention_row as i32),
        ("radius-message-table", t.radius_message_table as i32),
        ("radius-person-chip", t.radius_person_chip as i32),
        (
            "radius-person-chip-remove",
            t.radius_person_chip_remove as i32,
        ),
        ("radius-person-row", t.radius_person_row as i32),
        (
            "radius-person-picker-box",
            t.radius_person_picker_box as i32,
        ),
        (
            "radius-person-picker-list",
            t.radius_person_picker_list as i32,
        ),
        ("radius-reaction-picker", t.radius_reaction_picker as i32),
        ("radius-reaction-search", t.radius_reaction_search as i32),
        ("radius-reaction-cell", t.radius_reaction_cell as i32),
        ("radius-seen-by", t.radius_seen_by as i32),
        (
            "radius-select-bar-button",
            t.radius_select_bar_button as i32,
        ),
        ("radius-snippet-picker", t.radius_snippet_picker as i32),
        ("radius-snippet-row", t.radius_snippet_row as i32),
        ("radius-spell-menu", t.radius_spell_menu as i32),
        ("radius-choice-pill", t.radius_choice_pill as i32),
        ("radius-voice-unplayed", t.radius_voice_unplayed as i32),
        ("radius-voice-speed", t.radius_voice_speed as i32),
        ("radius-voice-progress", t.radius_voice_progress as i32),
        ("radius-reply-bar", t.radius_reply_bar as i32),
        ("radius-composer-box", t.radius_composer_box as i32),
        ("radius-pending-chip", t.radius_pending_chip as i32),
        (
            "radius-pending-chip-preview",
            t.radius_pending_chip_preview as i32,
        ),
        (
            "radius-pending-chip-remove",
            t.radius_pending_chip_remove as i32,
        ),
        ("radius-importance-tag", t.radius_importance_tag as i32),
        (
            "radius-importance-remove",
            t.radius_importance_remove as i32,
        ),
        ("radius-dictation-dot", t.radius_dictation_dot as i32),
        ("radius-dictation-level", t.radius_dictation_level as i32),
        ("radius-dictation", t.radius_dictation as i32),
        (
            "radius-voice-recorder-dot",
            t.radius_voice_recorder_dot as i32,
        ),
        (
            "radius-voice-recorder-send",
            t.radius_voice_recorder_send as i32,
        ),
        ("radius-voice-recorder", t.radius_voice_recorder as i32),
        ("radius-apps-row", t.radius_apps_row as i32),
        ("radius-apps-row-tile", t.radius_apps_row_tile as i32),
        ("radius-apps-panel", t.radius_apps_panel as i32),
        ("radius-format-button", t.radius_format_button as i32),
        ("radius-format-swatch", t.radius_format_swatch as i32),
        ("radius-stepper-button", t.radius_stepper_button as i32),
        ("radius-format-toggle", t.radius_format_toggle as i32),
        ("radius-format-preview", t.radius_format_preview as i32),
        ("radius-format-popup", t.radius_format_popup as i32),
        ("radius-format-insert", t.radius_format_insert as i32),
        (
            "radius-format-link-input",
            t.radius_format_link_input as i32,
        ),
        (
            "radius-emoji-suggestions",
            t.radius_emoji_suggestions as i32,
        ),
        ("radius-emoji-suggestion", t.radius_emoji_suggestion as i32),
        ("radius-emoji-panel", t.radius_emoji_panel as i32),
        ("radius-emoji-search", t.radius_emoji_search as i32),
        ("radius-emoji-tab", t.radius_emoji_tab as i32),
        ("radius-emoji-skin", t.radius_emoji_skin as i32),
        ("radius-composer-menu", t.radius_composer_menu as i32),
        (
            "radius-composer-menu-row",
            t.radius_composer_menu_row as i32,
        ),
        ("radius-send-option", t.radius_send_option as i32),
        ("radius-send-button", t.radius_send_button as i32),
        (
            "radius-send-options-button",
            t.radius_send_options_button as i32,
        ),
        ("radius-send-menu", t.radius_send_menu as i32),
        ("radius-quick-chip", t.radius_quick_chip as i32),
        ("radius-schedule-picker", t.radius_schedule_picker as i32),
        ("radius-schedule-field", t.radius_schedule_field as i32),
        ("radius-schedule-button", t.radius_schedule_button as i32),
        (
            "radius-schedule-day-cell",
            t.radius_schedule_day_cell as i32,
        ),
        ("radius-scheduled-bubble", t.radius_scheduled_bubble as i32),
        ("radius-header-menu", t.radius_header_menu as i32),
        ("radius-find-box", t.radius_find_box as i32),
        ("radius-header-tab", t.radius_header_tab as i32),
        ("radius-header-tab-line", t.radius_header_tab_line as i32),
        ("radius-header-tab-focus", t.radius_header_tab_focus as i32),
        ("radius-rename-box", t.radius_rename_box as i32),
        ("radius-people-button", t.radius_people_button as i32),
        ("radius-jump-pill", t.radius_jump_pill as i32),
        ("radius-history-pill", t.radius_history_pill as i32),
        ("radius-image-cell", t.radius_image_cell as i32),
        ("radius-message-bubble", t.radius_message_bubble as i32),
        (
            "radius-message-bubble-tight",
            t.radius_message_bubble_tight as i32,
        ),
        ("radius-quote", t.radius_quote as i32),
        ("radius-message-actions", t.radius_message_actions as i32),
        ("radius-quick-reaction", t.radius_quick_reaction as i32),
        ("radius-row-focus", t.radius_row_focus as i32),
        ("radius-posts-link", t.radius_posts_link as i32),
        (
            "radius-announcement-chip",
            t.radius_announcement_chip as i32,
        ),
        (
            "radius-announcement-headline",
            t.radius_announcement_headline as i32,
        ),
        (
            "radius-announcement-colour",
            t.radius_announcement_colour as i32,
        ),
        ("radius-post-card", t.radius_post_card as i32),
        ("radius-filter-row", t.radius_filter_row as i32),
        ("radius-filter-chip", t.radius_filter_chip as i32),
        (
            "radius-filter-chip-clear",
            t.radius_filter_chip_clear as i32,
        ),
        ("radius-filter-menu", t.radius_filter_menu as i32),
        ("radius-reactor-row", t.radius_reactor_row as i32),
        ("radius-reaction-card", t.radius_reaction_card as i32),
        ("radius-toast-button", t.radius_toast_button as i32),
        (
            "radius-toast-header-button",
            t.radius_toast_header_button as i32,
        ),
        ("radius-toast-reaction", t.radius_toast_reaction as i32),
        ("radius-toast", t.radius_toast as i32),
        ("radius-toast-icon", t.radius_toast_icon as i32),
        ("radius-toast-reactions", t.radius_toast_reactions as i32),
        ("radius-toast-reply", t.radius_toast_reply as i32),
        ("radius-toast-reply-send", t.radius_toast_reply_send as i32),
        ("radius-toast-menu", t.radius_toast_menu as i32),
        ("radius-settings-card", t.radius_settings_card as i32),
        (
            "radius-settings-row-ring",
            t.radius_settings_row_ring as i32,
        ),
        ("radius-zoom-button", t.radius_zoom_button as i32),
        ("radius-choice-radio", t.radius_choice_radio as i32),
        (
            "radius-settings-widget-ring",
            t.radius_settings_widget_ring as i32,
        ),
        (
            "radius-settings-nav-item",
            t.radius_settings_nav_item as i32,
        ),
        (
            "radius-settings-nav-mark",
            t.radius_settings_nav_mark as i32,
        ),
        ("radius-theme-tile", t.radius_theme_tile as i32),
        ("radius-theme-tile-dot", t.radius_theme_tile_dot as i32),
        ("radius-theme-tile-bar", t.radius_theme_tile_bar as i32),
        ("radius-theme-tile-ring", t.radius_theme_tile_ring as i32),
        (
            "radius-settings-select-button",
            t.radius_settings_select_button as i32,
        ),
        (
            "radius-settings-select-option",
            t.radius_settings_select_option as i32,
        ),
        (
            "radius-preview-rail-mark",
            t.radius_preview_rail_mark as i32,
        ),
        (
            "radius-preview-rail-badge",
            t.radius_preview_rail_badge as i32,
        ),
        ("radius-preview-chat-row", t.radius_preview_chat_row as i32),
        ("radius-preview-avatar", t.radius_preview_avatar as i32),
        ("radius-preview-presence", t.radius_preview_presence as i32),
        (
            "radius-preview-chat-badge",
            t.radius_preview_chat_badge as i32,
        ),
        ("radius-theme-preview", t.radius_theme_preview as i32),
        ("radius-preview-search", t.radius_preview_search as i32),
        ("radius-preview-bubble", t.radius_preview_bubble as i32),
        ("radius-preview-code", t.radius_preview_code as i32),
        ("radius-preview-box", t.radius_preview_box as i32),
        ("radius-preview-send", t.radius_preview_send as i32),
        ("radius-dry-run-row", t.radius_dry_run_row as i32),
        (
            "radius-settings-quick-reaction",
            t.radius_settings_quick_reaction as i32,
        ),
        ("radius-accent-swatch", t.radius_accent_swatch as i32),
        ("radius-test-meter", t.radius_test_meter as i32),
        (
            "radius-settings-progress",
            t.radius_settings_progress as i32,
        ),
        ("radius-report-json", t.radius_report_json as i32),
        ("radius-settings-notice", t.radius_settings_notice as i32),
        ("radius-status-menu-row", t.radius_status_menu_row as i32),
        ("radius-fly-panel", t.radius_fly_panel as i32),
        ("radius-account-entry", t.radius_account_entry as i32),
        (
            "radius-account-entry-icon",
            t.radius_account_entry_icon as i32,
        ),
        ("radius-profile-menu", t.radius_profile_menu as i32),
        (
            "radius-profile-menu-photo",
            t.radius_profile_menu_photo as i32,
        ),
        ("radius-call-audio-menu", t.radius_call_audio_menu as i32),
        ("radius-call-camera-menu", t.radius_call_camera_menu as i32),
        ("radius-call-keypad", t.radius_call_keypad as i32),
        ("radius-sharing-banner", t.radius_sharing_banner as i32),
        ("radius-view-menu", t.radius_view_menu as i32),
        ("radius-leave-menu", t.radius_leave_menu as i32),
        ("radius-leave-confirm", t.radius_leave_confirm as i32),
        ("radius-share-picker", t.radius_share_picker as i32),
        ("radius-share-menu", t.radius_share_menu as i32),
        ("radius-call-transfer", t.radius_call_transfer as i32),
        ("radius-clip-recorder", t.radius_clip_recorder as i32),
        ("radius-video-preview", t.radius_video_preview as i32),
        ("radius-engage-post", t.radius_engage_post as i32),
        ("radius-engage-new-post", t.radius_engage_new_post as i32),
        ("radius-engage-error", t.radius_engage_error as i32),
        ("radius-storyline-card", t.radius_storyline_card as i32),
        (
            "radius-storyline-compose",
            t.radius_storyline_compose as i32,
        ),
        ("radius-waiting-panel", t.radius_waiting_panel as i32),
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
        ("weight-app-tile-letter", t.weight_app_tile_letter),
        ("weight-nav-row-active", t.weight_nav_row_active),
        ("weight-nav-row", t.weight_nav_row),
        ("weight-nav-header", t.weight_nav_header),
        ("weight-app-card-title", t.weight_app_card_title),
        ("weight-file-card-kind", t.weight_file_card_kind),
        ("weight-attach-title", t.weight_attach_title),
        ("weight-loop-card-icon", t.weight_loop_card_icon),
        ("weight-meet-card-join", t.weight_meet_card_join),
        ("weight-card-banner", t.weight_card_banner),
        ("weight-card-fact-label", t.weight_card_fact_label),
        ("weight-date-month", t.weight_date_month),
        ("weight-drop-zone", t.weight_drop_zone),
        ("weight-empty-state-title", t.weight_empty_state_title),
        ("weight-page-empty-title", t.weight_page_empty_title),
        ("weight-gif-tab-active", t.weight_gif_tab_active),
        ("weight-gif-tab", t.weight_gif_tab),
        ("weight-loop-input-bold", t.weight_loop_input_bold),
        ("weight-loop-input", t.weight_loop_input),
        ("weight-loop-header", t.weight_loop_header),
        ("weight-oof-notice-title", t.weight_oof_notice_title),
        ("weight-pinned-sender", t.weight_pinned_sender),
        ("weight-save-format-title", t.weight_save_format_title),
        ("weight-seen-by-title", t.weight_seen_by_title),
        ("weight-select-bar-button", t.weight_select_bar_button),
        ("weight-snippet-name", t.weight_snippet_name),
        ("weight-voice-speed", t.weight_voice_speed),
        ("weight-reply-bar-author", t.weight_reply_bar_author),
        ("weight-composer-subject", t.weight_composer_subject),
        ("weight-pending-chip-name", t.weight_pending_chip_name),
        ("weight-importance-tag", t.weight_importance_tag),
        ("weight-dictation-status", t.weight_dictation_status),
        ("weight-apps-row-letter", t.weight_apps_row_letter),
        ("weight-apps-title", t.weight_apps_title),
        ("weight-apps-label", t.weight_apps_label),
        ("weight-apps-heading", t.weight_apps_heading),
        ("weight-format-button-bold", t.weight_format_button_bold),
        ("weight-format-button", t.weight_format_button),
        ("weight-format-toggle", t.weight_format_toggle),
        ("weight-format-preview-title", t.weight_format_preview_title),
        ("weight-format-popup-label", t.weight_format_popup_label),
        ("weight-emoji-recent", t.weight_emoji_recent),
        ("weight-schedule-title", t.weight_schedule_title),
        ("weight-schedule-continue", t.weight_schedule_continue),
        ("weight-schedule-month", t.weight_schedule_month),
        ("weight-header-tab-active", t.weight_header_tab_active),
        ("weight-header-tab", t.weight_header_tab),
        ("weight-chat-column-title", t.weight_chat_column_title),
        ("weight-jump-pill", t.weight_jump_pill),
        ("weight-history-pill-action", t.weight_history_pill_action),
        ("weight-post-sender", t.weight_post_sender),
        ("weight-image-overflow", t.weight_image_overflow),
        ("weight-new-line", t.weight_new_line),
        ("weight-bubble-sender", t.weight_bubble_sender),
        ("weight-importance", t.weight_importance),
        ("weight-subject", t.weight_subject),
        ("weight-quote-author", t.weight_quote_author),
        ("weight-undo", t.weight_undo),
        ("weight-translate-link", t.weight_translate_link),
        ("weight-failed-action", t.weight_failed_action),
        ("weight-posts-link-bold", t.weight_posts_link_bold),
        ("weight-posts-link", t.weight_posts_link),
        ("weight-post-reply", t.weight_post_reply),
        ("weight-thread-title", t.weight_thread_title),
        ("weight-filter-chip-active", t.weight_filter_chip_active),
        ("weight-filter-chip", t.weight_filter_chip),
        ("weight-toast-button", t.weight_toast_button),
        ("weight-toast-app", t.weight_toast_app),
        ("weight-toast-title", t.weight_toast_title),
        (
            "weight-settings-section-title",
            t.weight_settings_section_title,
        ),
        (
            "weight-settings-nav-item-active",
            t.weight_settings_nav_item_active,
        ),
        ("weight-settings-nav-item", t.weight_settings_nav_item),
        (
            "weight-theme-tile-name-checked",
            t.weight_theme_tile_name_checked,
        ),
        ("weight-theme-tile-name", t.weight_theme_tile_name),
        (
            "weight-theme-colour-row-name",
            t.weight_theme_colour_row_name,
        ),
        ("weight-preview-rail-badge", t.weight_preview_rail_badge),
        (
            "weight-preview-avatar-initials",
            t.weight_preview_avatar_initials,
        ),
        (
            "weight-preview-chat-name-unread",
            t.weight_preview_chat_name_unread,
        ),
        ("weight-preview-chat-name", t.weight_preview_chat_name),
        ("weight-preview-chat-badge", t.weight_preview_chat_badge),
        ("weight-preview-list-title", t.weight_preview_list_title),
        ("weight-preview-chat-title", t.weight_preview_chat_title),
        ("weight-preview-link", t.weight_preview_link),
        ("weight-preview-mention", t.weight_preview_mention),
        ("weight-preview-send", t.weight_preview_send),
        ("weight-theme-editor-heading", t.weight_theme_editor_heading),
        ("weight-accounts-org", t.weight_accounts_org),
        ("weight-accounts-code", t.weight_accounts_code),
        ("weight-accounts-added", t.weight_accounts_added),
        ("weight-notify-type-group", t.weight_notify_type_group),
        ("weight-accent-swatch-glyph", t.weight_accent_swatch_glyph),
        ("weight-storage-row-bold", t.weight_storage_row_bold),
        ("weight-storage-row", t.weight_storage_row),
        ("weight-speech-status", t.weight_speech_status),
        ("weight-report-status", t.weight_report_status),
        ("weight-snippet-form-title", t.weight_snippet_form_title),
        ("weight-settings-nav-title", t.weight_settings_nav_title),
        ("weight-settings-page-title", t.weight_settings_page_title),
        ("weight-profile-menu-org", t.weight_profile_menu_org),
        ("weight-profile-menu-name", t.weight_profile_menu_name),
        (
            "weight-profile-menu-accounts",
            t.weight_profile_menu_accounts,
        ),
        ("weight-account-entry-active", t.weight_account_entry_active),
        ("weight-account-entry", t.weight_account_entry),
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
        ("pad-nav-row-start", t.pad_nav_row_start as i32),
        ("pad-nav-row-end", t.pad_nav_row_end as i32),
        ("pad-app-card", t.pad_app_card as i32),
        ("pad-file-card-menu", t.pad_file_card_menu as i32),
        ("pad-attach-card", t.pad_attach_card as i32),
        ("pad-card-row-side", t.pad_card_row_side as i32),
        ("pad-card-banner-y", t.pad_card_banner_y as i32),
        ("pad-card-row-y", t.pad_card_row_y as i32),
        ("pad-card-actions-top", t.pad_card_actions_top as i32),
        ("pad-code-block-start", t.pad_code_block_start as i32),
        ("pad-code-block-y", t.pad_code_block_y as i32),
        ("pad-code-block-end", t.pad_code_block_end as i32),
        ("pad-empty-state-action", t.pad_empty_state_action as i32),
        ("pad-page-empty", t.pad_page_empty as i32),
        ("pad-page-empty-action", t.pad_page_empty_action as i32),
        ("pad-gif-picker", t.pad_gif_picker as i32),
        ("pad-loop-editor", t.pad_loop_editor as i32),
        ("pad-mention-row", t.pad_mention_row as i32),
        ("pad-message-table", t.pad_message_table as i32),
        ("pad-message-cell-x", t.pad_message_cell_x as i32),
        ("pad-message-cell-y", t.pad_message_cell_y as i32),
        ("pad-oof-notice-x", t.pad_oof_notice_x as i32),
        ("pad-oof-notice-y", t.pad_oof_notice_y as i32),
        ("pad-pinned-start", t.pad_pinned_start as i32),
        ("pad-pinned-end", t.pad_pinned_end as i32),
        ("pad-reaction-picker", t.pad_reaction_picker as i32),
        ("pad-reaction-search", t.pad_reaction_search as i32),
        ("pad-seen-by-header", t.pad_seen_by_header as i32),
        ("pad-seen-by-bottom", t.pad_seen_by_bottom as i32),
        ("pad-seen-by-row", t.pad_seen_by_row as i32),
        ("pad-select-bar", t.pad_select_bar as i32),
        ("pad-snippet-picker", t.pad_snippet_picker as i32),
        ("pad-snippet-row", t.pad_snippet_row as i32),
        ("pad-spell-menu", t.pad_spell_menu as i32),
        ("pad-reply-bar", t.pad_reply_bar as i32),
        ("pad-composer-side", t.pad_composer_side as i32),
        ("pad-composer-bottom", t.pad_composer_bottom as i32),
        ("pad-composer-top", t.pad_composer_top as i32),
        ("pad-composer-subject", t.pad_composer_subject as i32),
        ("pad-composer-extension", t.pad_composer_extension as i32),
        ("pad-pending-chip", t.pad_pending_chip as i32),
        ("pad-importance-start", t.pad_importance_start as i32),
        ("pad-importance-top", t.pad_importance_top as i32),
        (
            "pad-composer-toolbar-side",
            t.pad_composer_toolbar_side as i32,
        ),
        (
            "pad-composer-toolbar-bottom",
            t.pad_composer_toolbar_bottom as i32,
        ),
        ("pad-dictation", t.pad_dictation as i32),
        ("pad-voice-recorder-side", t.pad_voice_recorder_side as i32),
        ("pad-apps-row-side", t.pad_apps_row_side as i32),
        ("pad-apps-row-tile", t.pad_apps_row_tile as i32),
        ("pad-apps-panel", t.pad_apps_panel as i32),
        ("pad-format-preview", t.pad_format_preview as i32),
        ("pad-format-bar-side", t.pad_format_bar_side as i32),
        ("pad-format-bar-top", t.pad_format_bar_top as i32),
        ("pad-format-colours", t.pad_format_colours as i32),
        ("pad-format-menu", t.pad_format_menu as i32),
        ("pad-format-form", t.pad_format_form as i32),
        ("pad-emoji-suggestions", t.pad_emoji_suggestions as i32),
        ("pad-emoji-suggestion", t.pad_emoji_suggestion as i32),
        ("pad-emoji-panel", t.pad_emoji_panel as i32),
        ("pad-composer-menu", t.pad_composer_menu as i32),
        ("pad-composer-menu-row", t.pad_composer_menu_row as i32),
        ("pad-send-option-side", t.pad_send_option_side as i32),
        ("pad-send-menu", t.pad_send_menu as i32),
        ("pad-schedule-picker", t.pad_schedule_picker as i32),
        ("pad-schedule-field", t.pad_schedule_field as i32),
        ("pad-schedule-calendar", t.pad_schedule_calendar as i32),
        (
            "pad-schedule-banner-side",
            t.pad_schedule_banner_side as i32,
        ),
        ("pad-schedule-banner-top", t.pad_schedule_banner_top as i32),
        ("pad-scheduled-list-side", t.pad_scheduled_list_side as i32),
        ("pad-scheduled-list-top", t.pad_scheduled_list_top as i32),
        ("pad-scheduled-bubble", t.pad_scheduled_bubble as i32),
        (
            "pad-scheduled-bubble-start",
            t.pad_scheduled_bubble_start as i32,
        ),
        ("pad-header-menu", t.pad_header_menu as i32),
        ("pad-find-bar-start", t.pad_find_bar_start as i32),
        ("pad-find-bar-end", t.pad_find_bar_end as i32),
        ("pad-header-tab", t.pad_header_tab as i32),
        ("pad-pane-header-start", t.pad_pane_header_start as i32),
        ("pad-pane-header-end", t.pad_pane_header_end as i32),
        ("pad-chat-column-start", t.pad_chat_column_start as i32),
        ("pad-chat-column-end", t.pad_chat_column_end as i32),
        (
            "pad-chat-column-end-closable",
            t.pad_chat_column_end_closable as i32,
        ),
        ("pad-jump-bar-y", t.pad_jump_bar_y as i32),
        ("pad-chat-unavailable-x", t.pad_chat_unavailable_x as i32),
        ("pad-history-pill-x", t.pad_history_pill_x as i32),
        ("pad-chat-empty-x", t.pad_chat_empty_x as i32),
        ("pad-post-heading-top", t.pad_post_heading_top as i32),
        ("pad-post-item-top", t.pad_post_item_top as i32),
        ("pad-post-block-top", t.pad_post_block_top as i32),
        ("pad-post-item-start", t.pad_post_item_start as i32),
        ("pad-post-item-indent", t.pad_post_item_indent as i32),
        ("pad-message-row-select", t.pad_message_row_select as i32),
        ("pad-message-row-post-x", t.pad_message_row_post_x as i32),
        ("pad-message-row-x", t.pad_message_row_x as i32),
        (
            "pad-message-row-head-tight",
            t.pad_message_row_head_tight as i32,
        ),
        ("pad-message-row-head", t.pad_message_row_head as i32),
        ("pad-message-row-top", t.pad_message_row_top as i32),
        ("pad-day-line-y", t.pad_day_line_y as i32),
        ("pad-new-line-y", t.pad_new_line_y as i32),
        ("pad-bubble-x-flat", t.pad_bubble_x_flat as i32),
        ("pad-bubble-x", t.pad_bubble_x as i32),
        ("pad-bubble-top-flat", t.pad_bubble_top_flat as i32),
        ("pad-bubble-top", t.pad_bubble_top as i32),
        ("pad-bubble-bottom-flat", t.pad_bubble_bottom_flat as i32),
        ("pad-bubble-bottom", t.pad_bubble_bottom as i32),
        ("pad-quote", t.pad_quote as i32),
        ("pad-message-actions", t.pad_message_actions as i32),
        ("pad-announcement-bar-x", t.pad_announcement_bar_x as i32),
        ("pad-divider-top", t.pad_divider_top as i32),
        ("pad-divider-bottom", t.pad_divider_bottom as i32),
        ("pad-post-card-top", t.pad_post_card_top as i32),
        ("pad-post-card-bottom", t.pad_post_card_bottom as i32),
        ("pad-post-card-body-top", t.pad_post_card_body_top as i32),
        ("pad-post-replies-x", t.pad_post_replies_x as i32),
        ("pad-post-replies-top", t.pad_post_replies_top as i32),
        ("pad-post-reply-start", t.pad_post_reply_start as i32),
        (
            "pad-post-reactions-start",
            t.pad_post_reactions_start as i32,
        ),
        ("pad-thread-header-start", t.pad_thread_header_start as i32),
        ("pad-thread-header-end", t.pad_thread_header_end as i32),
        ("pad-thread-bottom", t.pad_thread_bottom as i32),
        ("pad-thread-divider-x", t.pad_thread_divider_x as i32),
        ("pad-filter-row-x", t.pad_filter_row_x as i32),
        ("pad-posts-bar-x", t.pad_posts_bar_x as i32),
        ("pad-filter-menu", t.pad_filter_menu as i32),
        ("pad-order-menu", t.pad_order_menu as i32),
        ("pad-reactor-row-x", t.pad_reactor_row_x as i32),
        ("pad-reaction-card", t.pad_reaction_card as i32),
        ("pad-toast", t.pad_toast as i32),
        ("pad-toast-reactions", t.pad_toast_reactions as i32),
        ("pad-toast-reply-start", t.pad_toast_reply_start as i32),
        ("pad-toast-reply-end", t.pad_toast_reply_end as i32),
        ("pad-settings-page", t.pad_settings_page as i32),
        (
            "pad-settings-page-narrow",
            t.pad_settings_page_narrow as i32,
        ),
        ("pad-settings-row-x", t.pad_settings_row_x as i32),
        ("pad-settings-row-y", t.pad_settings_row_y as i32),
        ("pad-settings-nav", t.pad_settings_nav as i32),
        ("pad-settings-card", t.pad_settings_card as i32),
        (
            "pad-settings-section-title",
            t.pad_settings_section_title as i32,
        ),
        ("pad-zoom-row-label", t.pad_zoom_row_label as i32),
        ("pad-zoom-row-stepper", t.pad_zoom_row_stepper as i32),
        (
            "pad-settings-choice-pill",
            t.pad_settings_choice_pill as i32,
        ),
        ("pad-page-note", t.pad_page_note as i32),
        ("pad-accounts-group", t.pad_accounts_group as i32),
        ("pad-settings-notice-x", t.pad_settings_notice_x as i32),
        ("pad-settings-notice-y", t.pad_settings_notice_y as i32),
        (
            "pad-settings-notice-edge",
            t.pad_settings_notice_edge as i32,
        ),
        ("pad-fly-panel", t.pad_fly_panel as i32),
        (
            "pad-status-menu-row-start",
            t.pad_status_menu_row_start as i32,
        ),
        ("pad-status-menu-row-end", t.pad_status_menu_row_end as i32),
        ("pad-account-entry-start", t.pad_account_entry_start as i32),
        ("pad-account-entry-end", t.pad_account_entry_end as i32),
        ("pad-account-entry-y", t.pad_account_entry_y as i32),
        ("pad-profile-menu-top", t.pad_profile_menu_top as i32),
        ("pad-profile-menu-bottom", t.pad_profile_menu_bottom as i32),
        ("pad-profile-menu-x", t.pad_profile_menu_x as i32),
        (
            "pad-profile-menu-card-top",
            t.pad_profile_menu_card_top as i32,
        ),
        (
            "pad-profile-menu-card-bottom",
            t.pad_profile_menu_card_bottom as i32,
        ),
        (
            "pad-profile-menu-editor-top",
            t.pad_profile_menu_editor_top as i32,
        ),
        ("pad-dialog-actions-top", t.pad_dialog_actions_top as i32),
        ("pad-preview-rail-top", t.pad_preview_rail_top as i32),
        ("pad-preview-chat-list", t.pad_preview_chat_list as i32),
        (
            "pad-preview-messages-compact",
            t.pad_preview_messages_compact as i32,
        ),
        ("pad-preview-messages", t.pad_preview_messages as i32),
        (
            "pad-theme-editor-colours-end",
            t.pad_theme_editor_colours_end as i32,
        ),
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
        ("gap-nav-row", t.gap_nav_row as i32),
        ("gap-app-card", t.gap_app_card as i32),
        ("gap-app-card-text", t.gap_app_card_text as i32),
        ("gap-app-card-title", t.gap_app_card_title as i32),
        ("gap-attach-card", t.gap_attach_card as i32),
        ("gap-card-fact", t.gap_card_fact as i32),
        ("gap-card-columns", t.gap_card_columns as i32),
        ("gap-card-column", t.gap_card_column as i32),
        ("gap-card-actions", t.gap_card_actions as i32),
        ("gap-card-input", t.gap_card_input as i32),
        ("gap-card-choices", t.gap_card_choices as i32),
        ("gap-card-choice", t.gap_card_choice as i32),
        ("gap-date-time-field", t.gap_date_time_field as i32),
        ("gap-date-time-row", t.gap_date_time_row as i32),
        ("gap-dial-keys", t.gap_dial_keys as i32),
        ("gap-empty-state", t.gap_empty_state as i32),
        ("gap-empty-state-compact", t.gap_empty_state_compact as i32),
        ("gap-page-empty", t.gap_page_empty as i32),
        ("gap-gif-picker", t.gap_gif_picker as i32),
        ("gap-gif-tabs", t.gap_gif_tabs as i32),
        ("gap-level-meter", t.gap_level_meter as i32),
        ("gap-loop-editor", t.gap_loop_editor as i32),
        ("gap-loop-header", t.gap_loop_header as i32),
        ("gap-loop-row", t.gap_loop_row as i32),
        ("gap-loop-chips", t.gap_loop_chips as i32),
        ("gap-mention-row", t.gap_mention_row as i32),
        ("gap-oof-notice", t.gap_oof_notice as i32),
        ("gap-person-picker", t.gap_person_picker as i32),
        ("gap-pinned", t.gap_pinned as i32),
        ("gap-pinned-text", t.gap_pinned_text as i32),
        ("gap-reaction-picker", t.gap_reaction_picker as i32),
        ("gap-reaction-search", t.gap_reaction_search as i32),
        ("gap-reaction-grid", t.gap_reaction_grid as i32),
        ("gap-seen-by-row", t.gap_seen_by_row as i32),
        ("gap-select-bar", t.gap_select_bar as i32),
        ("gap-choice-pill-row", t.gap_choice_pill_row as i32),
        ("gap-waveform", t.gap_waveform as i32),
        ("gap-voice-transcript", t.gap_voice_transcript as i32),
        ("gap-voice-player", t.gap_voice_player as i32),
        ("gap-voice-player-row", t.gap_voice_player_row as i32),
        ("gap-voice-info", t.gap_voice_info as i32),
        ("gap-voice-clock", t.gap_voice_clock as i32),
        ("gap-voice-switch", t.gap_voice_switch as i32),
        ("gap-voice-status", t.gap_voice_status as i32),
        ("gap-reply-bar", t.gap_reply_bar as i32),
        ("gap-pending-chip", t.gap_pending_chip as i32),
        ("gap-composer-toolbar", t.gap_composer_toolbar as i32),
        ("gap-dictation", t.gap_dictation as i32),
        ("gap-dictation-text", t.gap_dictation_text as i32),
        ("gap-dictation-status", t.gap_dictation_status as i32),
        ("gap-voice-recorder", t.gap_voice_recorder as i32),
        (
            "gap-voice-recorder-status",
            t.gap_voice_recorder_status as i32,
        ),
        (
            "gap-voice-recorder-clock",
            t.gap_voice_recorder_clock as i32,
        ),
        (
            "gap-voice-recorder-preview",
            t.gap_voice_recorder_preview as i32,
        ),
        ("gap-apps-row", t.gap_apps_row as i32),
        ("gap-apps-panel", t.gap_apps_panel as i32),
        ("gap-apps-head", t.gap_apps_head as i32),
        ("gap-apps-commands", t.gap_apps_commands as i32),
        ("gap-apps-section", t.gap_apps_section as i32),
        ("gap-apps-actions", t.gap_apps_actions as i32),
        ("gap-apps-cards", t.gap_apps_cards as i32),
        ("gap-apps-card-row", t.gap_apps_card_row as i32),
        ("gap-stepper", t.gap_stepper as i32),
        ("gap-format-preview", t.gap_format_preview as i32),
        (
            "gap-format-preview-parts",
            t.gap_format_preview_parts as i32,
        ),
        ("gap-format-bar", t.gap_format_bar as i32),
        ("gap-format-colours", t.gap_format_colours as i32),
        ("gap-format-swatches", t.gap_format_swatches as i32),
        ("gap-format-menu", t.gap_format_menu as i32),
        ("gap-format-list", t.gap_format_list as i32),
        ("gap-format-form", t.gap_format_form as i32),
        ("gap-format-form-row", t.gap_format_form_row as i32),
        ("gap-emoji-suggestion", t.gap_emoji_suggestion as i32),
        ("gap-emoji-panel", t.gap_emoji_panel as i32),
        ("gap-emoji-tabs", t.gap_emoji_tabs as i32),
        ("gap-emoji-skin", t.gap_emoji_skin as i32),
        ("gap-composer-menu", t.gap_composer_menu as i32),
        ("gap-composer-menu-row", t.gap_composer_menu_row as i32),
        ("gap-send-option", t.gap_send_option as i32),
        ("gap-schedule-picker", t.gap_schedule_picker as i32),
        ("gap-schedule-row", t.gap_schedule_row as i32),
        ("gap-schedule-field", t.gap_schedule_field as i32),
        ("gap-schedule-messages", t.gap_schedule_messages as i32),
        ("gap-schedule-buttons", t.gap_schedule_buttons as i32),
        ("gap-schedule-calendar", t.gap_schedule_calendar as i32),
        ("gap-schedule-month-head", t.gap_schedule_month_head as i32),
        ("gap-schedule-banner", t.gap_schedule_banner as i32),
        ("gap-scheduled-list", t.gap_scheduled_list as i32),
        ("gap-scheduled-bubble", t.gap_scheduled_bubble as i32),
        ("gap-scheduled-head", t.gap_scheduled_head as i32),
        ("gap-remove-history", t.gap_remove_history as i32),
        (
            "gap-remove-history-buttons",
            t.gap_remove_history_buttons as i32,
        ),
        ("gap-find-bar", t.gap_find_bar as i32),
        ("gap-pane-header", t.gap_pane_header as i32),
        ("gap-chat-column", t.gap_chat_column as i32),
        ("gap-jump-bar", t.gap_jump_bar as i32),
        ("gap-chat-unavailable", t.gap_chat_unavailable as i32),
        ("gap-history-pill", t.gap_history_pill as i32),
        ("gap-chat-empty", t.gap_chat_empty as i32),
        ("gap-post-header", t.gap_post_header as i32),
        ("gap-post-item", t.gap_post_item as i32),
        ("gap-message-row-tight", t.gap_message_row_tight as i32),
        ("gap-message-row", t.gap_message_row as i32),
        ("gap-day-line", t.gap_day_line as i32),
        ("gap-new-line", t.gap_new_line as i32),
        ("gap-message-line", t.gap_message_line as i32),
        ("gap-bubble-post", t.gap_bubble_post as i32),
        ("gap-bubble-tight", t.gap_bubble_tight as i32),
        ("gap-bubble-flat", t.gap_bubble_flat as i32),
        ("gap-bubble", t.gap_bubble as i32),
        ("gap-bubble-header", t.gap_bubble_header as i32),
        ("gap-quote", t.gap_quote as i32),
        ("gap-deleted-line", t.gap_deleted_line as i32),
        ("gap-message-parts", t.gap_message_parts as i32),
        ("gap-translate-line", t.gap_translate_line as i32),
        ("gap-reaction-row", t.gap_reaction_row as i32),
        ("gap-failed-line", t.gap_failed_line as i32),
        ("gap-reply-link", t.gap_reply_link as i32),
        ("gap-receipt", t.gap_receipt as i32),
        ("gap-receipt-overlap", t.gap_receipt_overlap as i32),
        ("gap-receipt-compact", t.gap_receipt_compact as i32),
        ("gap-announcement-bar", t.gap_announcement_bar as i32),
        (
            "gap-announcement-colours",
            t.gap_announcement_colours as i32,
        ),
        ("gap-divider", t.gap_divider as i32),
        ("gap-post-card", t.gap_post_card as i32),
        ("gap-post-replies", t.gap_post_replies as i32),
        ("gap-post-reply", t.gap_post_reply as i32),
        ("gap-post-reactions", t.gap_post_reactions as i32),
        ("gap-thread-header", t.gap_thread_header as i32),
        ("gap-thread-title", t.gap_thread_title as i32),
        ("gap-filter-row", t.gap_filter_row as i32),
        ("gap-posts-bar", t.gap_posts_bar as i32),
        ("gap-posts-empty", t.gap_posts_empty as i32),
        ("gap-reactor-row", t.gap_reactor_row as i32),
        ("gap-toast", t.gap_toast as i32),
        ("gap-toast-header", t.gap_toast_header as i32),
        ("gap-toast-message", t.gap_toast_message as i32),
        ("gap-toast-text", t.gap_toast_text as i32),
        ("gap-toast-reactions", t.gap_toast_reactions as i32),
        ("gap-toast-actions", t.gap_toast_actions as i32),
        ("gap-toast-reply", t.gap_toast_reply as i32),
        ("gap-toasts-square", t.gap_toasts_square as i32),
        ("gap-toasts", t.gap_toasts as i32),
        ("gap-settings-section", t.gap_settings_section as i32),
        ("gap-settings-heading", t.gap_settings_heading as i32),
        ("gap-settings-control", t.gap_settings_control as i32),
        (
            "gap-settings-section-title",
            t.gap_settings_section_title as i32,
        ),
        ("gap-settings-row-stack", t.gap_settings_row_stack as i32),
        ("gap-settings-row-text", t.gap_settings_row_text as i32),
        (
            "gap-settings-row-control",
            t.gap_settings_row_control as i32,
        ),
        ("gap-settings-block", t.gap_settings_block as i32),
        ("gap-settings-page", t.gap_settings_page as i32),
        ("gap-zoom-row", t.gap_zoom_row as i32),
        ("gap-settings-select", t.gap_settings_select as i32),
        (
            "gap-settings-select-list",
            t.gap_settings_select_list as i32,
        ),
        ("gap-settings-nav", t.gap_settings_nav as i32),
        ("gap-settings-nav-header", t.gap_settings_nav_header as i32),
        ("gap-quick-reactions", t.gap_quick_reactions as i32),
        ("gap-accounts-group", t.gap_accounts_group as i32),
        ("gap-accounts-entry", t.gap_accounts_entry as i32),
        ("gap-accounts-add", t.gap_accounts_add as i32),
        ("gap-accounts-added", t.gap_accounts_added as i32),
        ("gap-accounts-actions", t.gap_accounts_actions as i32),
        ("gap-keyword-add", t.gap_keyword_add as i32),
        ("gap-zone-picker", t.gap_zone_picker as i32),
        ("gap-quiet-hours", t.gap_quiet_hours as i32),
        ("gap-quiet-hours-fields", t.gap_quiet_hours_fields as i32),
        ("gap-sound-row", t.gap_sound_row as i32),
        ("gap-theme-actions", t.gap_theme_actions as i32),
        ("gap-theme-buttons", t.gap_theme_buttons as i32),
        ("gap-theme-schedule", t.gap_theme_schedule as i32),
        ("gap-accent-swatches", t.gap_accent_swatches as i32),
        ("gap-text-size", t.gap_text_size as i32),
        ("gap-test-meter", t.gap_test_meter as i32),
        ("gap-call-target-row", t.gap_call_target_row as i32),
        ("gap-ringtone", t.gap_ringtone as i32),
        ("gap-storage-actions", t.gap_storage_actions as i32),
        ("gap-speech-actions", t.gap_speech_actions as i32),
        ("gap-report-entry", t.gap_report_entry as i32),
        ("gap-snippet-form", t.gap_snippet_form as i32),
        (
            "gap-snippet-form-actions",
            t.gap_snippet_form_actions as i32,
        ),
        ("gap-status-menu-row", t.gap_status_menu_row as i32),
        ("gap-account-entry", t.gap_account_entry as i32),
        ("gap-profile-menu", t.gap_profile_menu as i32),
        ("gap-profile-menu-org", t.gap_profile_menu_org as i32),
        ("gap-profile-menu-card", t.gap_profile_menu_card as i32),
        ("gap-profile-menu-name", t.gap_profile_menu_name as i32),
        ("gap-profile-menu-link", t.gap_profile_menu_link as i32),
        ("gap-profile-menu-oof", t.gap_profile_menu_oof as i32),
        ("gap-profile-menu-editor", t.gap_profile_menu_editor as i32),
        (
            "gap-profile-menu-editor-row",
            t.gap_profile_menu_editor_row as i32,
        ),
        (
            "gap-profile-menu-confirm",
            t.gap_profile_menu_confirm as i32,
        ),
        (
            "gap-profile-menu-confirm-actions",
            t.gap_profile_menu_confirm_actions as i32,
        ),
        ("gap-profile-menu-custom", t.gap_profile_menu_custom as i32),
        ("gap-confirm-dialog", t.gap_confirm_dialog as i32),
        ("gap-dialog-actions", t.gap_dialog_actions as i32),
        ("gap-preview-chat-list", t.gap_preview_chat_list as i32),
        (
            "gap-preview-messages-compact",
            t.gap_preview_messages_compact as i32,
        ),
        ("gap-preview-messages", t.gap_preview_messages as i32),
        ("gap-theme-colour-row", t.gap_theme_colour_row as i32),
        (
            "gap-theme-colour-row-swatches",
            t.gap_theme_colour_row_swatches as i32,
        ),
        (
            "gap-theme-editor-preview",
            t.gap_theme_editor_preview as i32,
        ),
        (
            "gap-theme-editor-colours",
            t.gap_theme_editor_colours as i32,
        ),
        ("gap-theme-editor-rows", t.gap_theme_editor_rows as i32),
        (
            "gap-theme-editor-adjusted",
            t.gap_theme_editor_adjusted as i32,
        ),
        ("elev-dialog", t.elev_dialog as i32),
        ("elev-link-pill", t.elev_link_pill as i32),
        ("elev-link-pill-y", t.elev_link_pill_y as i32),
        ("elev-menu", t.elev_menu as i32),
        ("elev-tooltip", t.elev_tooltip as i32),
        ("elev-tooltip-y", t.elev_tooltip_y as i32),
        ("elev-file-card-menu", t.elev_file_card_menu as i32),
        ("elev-reaction-picker", t.elev_reaction_picker as i32),
        ("elev-seen-by", t.elev_seen_by as i32),
        ("elev-spell-menu", t.elev_spell_menu as i32),
        ("elev-apps-panel", t.elev_apps_panel as i32),
        ("elev-thread-panel", t.elev_thread_panel as i32),
        ("elev-reaction-card", t.elev_reaction_card as i32),
        ("elev-toast", t.elev_toast as i32),
        ("elev-toast-reactions", t.elev_toast_reactions as i32),
        ("elev-toast-menu", t.elev_toast_menu as i32),
        ("elev-fly-panel", t.elev_fly_panel as i32),
        ("elev-profile-menu", t.elev_profile_menu as i32),
        ("pad-app-rail-top", t.pad_app_rail_top as i32),
        ("radius-rail-item", t.radius_rail_item as i32),
        ("radius-rail-mark", t.radius_rail_mark as i32),
        ("gap-rail-item", t.gap_rail_item as i32),
        ("text-rail-label", t.text_rail_label as i32),
        ("radius-rail-badge", t.radius_rail_badge as i32),
        ("text-rail-badge", t.text_rail_badge as i32),
        ("weight-rail-badge", t.weight_rail_badge),
        ("gap-form-field", t.gap_form_field as i32),
        ("text-form-field-label", t.text_form_field_label as i32),
        ("gap-form-field-row", t.gap_form_field_row as i32),
        ("gap-form-field-date", t.gap_form_field_date as i32),
        ("gap-rail-apps", t.gap_rail_apps as i32),
        ("radius-flyout-row", t.radius_flyout_row as i32),
        ("pad-flyout-row", t.pad_flyout_row as i32),
        ("gap-flyout-row", t.gap_flyout_row as i32),
        ("text-flyout-row-name", t.text_flyout_row_name as i32),
        ("text-flyout-row-detail", t.text_flyout_row_detail as i32),
        ("radius-flyout-pin", t.radius_flyout_pin as i32),
        ("radius-apps-flyout", t.radius_apps_flyout as i32),
        ("elev-apps-flyout", t.elev_apps_flyout as i32),
        ("pad-apps-flyout", t.pad_apps_flyout as i32),
        ("gap-apps-flyout", t.gap_apps_flyout as i32),
        ("gap-apps-flyout-head", t.gap_apps_flyout_head as i32),
        ("text-apps-flyout-title", t.text_apps_flyout_title as i32),
        ("weight-apps-flyout-title", t.weight_apps_flyout_title),
        ("text-apps-flyout-note", t.text_apps_flyout_note as i32),
        ("pad-apps-form", t.pad_apps_form as i32),
        ("gap-apps-form", t.gap_apps_form as i32),
        ("text-apps-form-title", t.text_apps_form_title as i32),
        ("weight-apps-form-title", t.weight_apps_form_title),
        ("text-apps-form-body", t.text_apps_form_body as i32),
        ("gap-apps-form-choices", t.gap_apps_form_choices as i32),
        ("radius-apps-form-choice", t.radius_apps_form_choice as i32),
        ("text-apps-form-choice", t.text_apps_form_choice as i32),
        ("text-apps-form-error", t.text_apps_form_error as i32),
        ("gap-apps-form-buttons", t.gap_apps_form_buttons as i32),
        ("radius-update-chip", t.radius_update_chip as i32),
        ("gap-update-chip", t.gap_update_chip as i32),
        ("text-update-chip", t.text_update_chip as i32),
        ("weight-update-chip", t.weight_update_chip),
        ("text-update-chip-tip", t.text_update_chip_tip as i32),
        ("pad-app-top-bar", t.pad_app_top_bar as i32),
        ("gap-app-top-bar", t.gap_app_top_bar as i32),
        ("gap-app-top-bar-title", t.gap_app_top_bar_title as i32),
        ("text-app-top-bar-title", t.text_app_top_bar_title as i32),
        ("weight-app-top-bar-title", t.weight_app_top_bar_title),
        ("text-app-top-bar-status", t.text_app_top_bar_status as i32),
        ("radius-others-dot", t.radius_others_dot as i32),
        ("radius-nav-button", t.radius_nav_button as i32),
        ("radius-top-search", t.radius_top_search as i32),
        ("pad-top-search", t.pad_top_search as i32),
        ("gap-top-search", t.gap_top_search as i32),
        ("text-top-search-input", t.text_top_search_input as i32),
        ("radius-top-search-clear", t.radius_top_search_clear as i32),
        ("text-top-search-hint", t.text_top_search_hint as i32),
        ("pad-drop-section", t.pad_drop_section as i32),
        ("text-drop-section", t.text_drop_section as i32),
        ("weight-drop-section", t.weight_drop_section),
        ("radius-drop-row", t.radius_drop_row as i32),
        ("pad-drop-row", t.pad_drop_row as i32),
        ("gap-drop-row", t.gap_drop_row as i32),
        ("gap-drop-row-text", t.gap_drop_row_text as i32),
        ("gap-drop-row-title", t.gap_drop_row_title as i32),
        ("text-drop-row-title", t.text_drop_row_title as i32),
        ("weight-drop-row-title", t.weight_drop_row_title),
        ("text-drop-row-subtitle", t.text_drop_row_subtitle as i32),
        ("text-drop-row-time", t.text_drop_row_time as i32),
        ("radius-search-dropdown", t.radius_search_dropdown as i32),
        ("elev-search-dropdown", t.elev_search_dropdown as i32),
        (
            "text-search-dropdown-empty",
            t.text_search_dropdown_empty as i32,
        ),
        ("pad-search-dropdown", t.pad_search_dropdown as i32),
        ("radius-more-button", t.radius_more_button as i32),
        ("radius-more-menu", t.radius_more_menu as i32),
        ("elev-more-menu", t.elev_more_menu as i32),
        ("pad-more-menu", t.pad_more_menu as i32),
        ("gap-more-menu", t.gap_more_menu as i32),
        ("radius-channel-line", t.radius_channel_line as i32),
        ("radius-list-mark", t.radius_list_mark as i32),
        ("pad-channel-line-start", t.pad_channel_line_start as i32),
        ("pad-channel-line-end", t.pad_channel_line_end as i32),
        ("gap-channel-line", t.gap_channel_line as i32),
        ("text-channel-line", t.text_channel_line as i32),
        ("weight-channel-line-unread", t.weight_channel_line_unread),
        ("weight-channel-line", t.weight_channel_line),
        ("radius-hidden-row", t.radius_hidden_row as i32),
        ("pad-hidden-row", t.pad_hidden_row as i32),
        ("gap-hidden-row", t.gap_hidden_row as i32),
        ("text-hidden-row", t.text_hidden_row as i32),
        ("radius-more-row", t.radius_more_row as i32),
        ("text-more-row", t.text_more_row as i32),
        ("pad-popup-menu", t.pad_popup_menu as i32),
        ("pad-filter-empty-top", t.pad_filter_empty_top as i32),
        ("pad-filter-empty-bottom", t.pad_filter_empty_bottom as i32),
        ("pad-filter-empty-side", t.pad_filter_empty_side as i32),
        ("gap-filter-empty", t.gap_filter_empty as i32),
        ("text-filter-empty", t.text_filter_empty as i32),
        ("radius-chat-row", t.radius_chat_row as i32),
        ("pad-chat-row-start", t.pad_chat_row_start as i32),
        ("pad-chat-row-end-hover", t.pad_chat_row_end_hover as i32),
        ("pad-chat-row-end", t.pad_chat_row_end as i32),
        ("gap-chat-row-compact", t.gap_chat_row_compact as i32),
        ("gap-chat-row", t.gap_chat_row as i32),
        (
            "radius-channel-badge-compact",
            t.radius_channel_badge_compact as i32,
        ),
        ("radius-channel-badge", t.radius_channel_badge as i32),
        ("gap-chat-row-text", t.gap_chat_row_text as i32),
        ("gap-chat-row-title", t.gap_chat_row_title as i32),
        ("text-chat-row-title", t.text_chat_row_title as i32),
        (
            "weight-chat-row-title-unread",
            t.weight_chat_row_title_unread,
        ),
        ("weight-chat-row-title", t.weight_chat_row_title),
        ("text-chat-row-mention", t.text_chat_row_mention as i32),
        ("weight-chat-row-mention", t.weight_chat_row_mention),
        ("text-chat-row-time", t.text_chat_row_time as i32),
        ("text-chat-row-muted", t.text_chat_row_muted as i32),
        ("gap-chat-row-preview", t.gap_chat_row_preview as i32),
        ("text-chat-row-draft", t.text_chat_row_draft as i32),
        (
            "weight-chat-row-preview-unread",
            t.weight_chat_row_preview_unread,
        ),
        ("weight-chat-row-preview", t.weight_chat_row_preview),
        ("text-chat-row-preview", t.text_chat_row_preview as i32),
        (
            "radius-chat-row-unread-dot",
            t.radius_chat_row_unread_dot as i32,
        ),
        ("radius-new-message-row", t.radius_new_message_row as i32),
        (
            "pad-new-message-row-start",
            t.pad_new_message_row_start as i32,
        ),
        ("pad-new-message-row-end", t.pad_new_message_row_end as i32),
        ("gap-new-message-row", t.gap_new_message_row as i32),
        (
            "radius-new-message-avatar",
            t.radius_new_message_avatar as i32,
        ),
        ("text-new-message-row", t.text_new_message_row as i32),
        ("radius-away-card", t.radius_away_card as i32),
        ("pad-away-card", t.pad_away_card as i32),
        ("gap-away-card", t.gap_away_card as i32),
        ("gap-away-card-head", t.gap_away_card_head as i32),
        ("text-away-card-title", t.text_away_card_title as i32),
        ("weight-away-card-title", t.weight_away_card_title),
        ("text-away-card-summary", t.text_away_card_summary as i32),
        (
            "pad-sidebar-header-start",
            t.pad_sidebar_header_start as i32,
        ),
        ("pad-sidebar-header-end", t.pad_sidebar_header_end as i32),
        ("text-sidebar-title", t.text_sidebar_title as i32),
        ("weight-sidebar-title", t.weight_sidebar_title),
        ("pad-sidebar-tools-side", t.pad_sidebar_tools_side as i32),
        (
            "pad-sidebar-tools-bottom",
            t.pad_sidebar_tools_bottom as i32,
        ),
        ("gap-sidebar-tools", t.gap_sidebar_tools as i32),
        ("pad-sidebar-away", t.pad_sidebar_away as i32),
        ("pad-chat-list", t.pad_chat_list as i32),
        ("gap-chat-list", t.gap_chat_list as i32),
        ("text-chat-list-empty", t.text_chat_list_empty as i32),
        ("pad-team-list", t.pad_team_list as i32),
        ("gap-team-list", t.gap_team_list as i32),
        ("radius-team-row", t.radius_team_row as i32),
        ("pad-team-row", t.pad_team_row as i32),
        ("gap-team-row", t.gap_team_row as i32),
        ("text-team-row", t.text_team_row as i32),
        ("weight-team-row", t.weight_team_row),
        ("pad-sidebar-section", t.pad_sidebar_section as i32),
        ("text-sidebar-section", t.text_sidebar_section as i32),
        ("radius-menu-back-row", t.radius_menu_back_row as i32),
        ("pad-menu-back-row", t.pad_menu_back_row as i32),
        ("gap-menu-back-row", t.gap_menu_back_row as i32),
        ("text-menu-back-row", t.text_menu_back_row as i32),
        ("pad-sort-choices", t.pad_sort_choices as i32),
        ("text-sort-choices", t.text_sort_choices as i32),
        ("radius-section-head", t.radius_section_head as i32),
        ("pad-section-head", t.pad_section_head as i32),
        ("gap-section-head", t.gap_section_head as i32),
        ("text-section-head", t.text_section_head as i32),
        ("weight-section-head", t.weight_section_head),
        ("radius-section-head-dot", t.radius_section_head_dot as i32),
        ("gap-section-dialog", t.gap_section_dialog as i32),
        (
            "gap-section-dialog-buttons",
            t.gap_section_dialog_buttons as i32,
        ),
        ("gap-leave-channel", t.gap_leave_channel as i32),
        ("text-leave-channel", t.text_leave_channel as i32),
        (
            "gap-leave-channel-buttons",
            t.gap_leave_channel_buttons as i32,
        ),
        ("radius-quick-count", t.radius_quick_count as i32),
        ("text-quick-count", t.text_quick_count as i32),
        ("weight-quick-count-strong", t.weight_quick_count_strong),
        ("weight-quick-count", t.weight_quick_count),
        ("radius-quick-row", t.radius_quick_row as i32),
        ("text-quick-row", t.text_quick_row as i32),
        ("weight-quick-row-strong", t.weight_quick_row_strong),
        ("weight-quick-row", t.weight_quick_row),
        ("radius-chat-tip", t.radius_chat_tip as i32),
        ("elev-chat-tip", t.elev_chat_tip as i32),
        ("pad-chat-tip", t.pad_chat_tip as i32),
        ("gap-chat-tip", t.gap_chat_tip as i32),
        ("text-chat-tip-title", t.text_chat_tip_title as i32),
        ("weight-chat-tip-title", t.weight_chat_tip_title),
        ("gap-chat-tip-row", t.gap_chat_tip_row as i32),
        ("text-chat-tip-kind", t.text_chat_tip_kind as i32),
        ("radius-community-row", t.radius_community_row as i32),
        ("pad-community-row", t.pad_community_row as i32),
        ("gap-community-row", t.gap_community_row as i32),
        ("text-community-row", t.text_community_row as i32),
        ("radius-parity-notice", t.radius_parity_notice as i32),
        ("pad-parity-notice-start", t.pad_parity_notice_start as i32),
        ("pad-parity-notice-end", t.pad_parity_notice_end as i32),
        ("gap-parity-notice", t.gap_parity_notice as i32),
        ("text-parity-notice", t.text_parity_notice as i32),
        ("radius-meet-button", t.radius_meet_button as i32),
        ("pad-meet-button", t.pad_meet_button as i32),
        ("gap-meet-button", t.gap_meet_button as i32),
        ("text-meet-button", t.text_meet_button as i32),
        ("radius-join-button", t.radius_join_button as i32),
        ("text-join-button", t.text_join_button as i32),
        ("weight-join-button", t.weight_join_button),
        ("gap-teams-button-row", t.gap_teams_button_row as i32),
        ("radius-member-line", t.radius_member_line as i32),
        ("pad-member-line", t.pad_member_line as i32),
        ("gap-member-line", t.gap_member_line as i32),
        ("radius-member-check", t.radius_member_check as i32),
        ("radius-member-icon", t.radius_member_icon as i32),
        ("text-member-name", t.text_member_name as i32),
        ("text-member-detail", t.text_member_detail as i32),
        ("pad-teams-dialog-body", t.pad_teams_dialog_body as i32),
        ("gap-teams-confirm", t.gap_teams_confirm as i32),
        ("text-teams-confirm", t.text_teams_confirm as i32),
        ("gap-teams-join", t.gap_teams_join as i32),
        ("text-teams-join-info", t.text_teams_join_info as i32),
        ("gap-teams-new-channel", t.gap_teams_new_channel as i32),
        ("text-teams-dialog-label", t.text_teams_dialog_label as i32),
        ("text-teams-dialog-hint", t.text_teams_dialog_hint as i32),
        (
            "gap-teams-new-channel-layout",
            t.gap_teams_new_channel_layout as i32,
        ),
        (
            "gap-teams-new-channel-people",
            t.gap_teams_new_channel_people as i32,
        ),
        ("gap-teams-edit-channel", t.gap_teams_edit_channel as i32),
        ("gap-teams-perm-row", t.gap_teams_perm_row as i32),
        ("text-teams-perm-row", t.text_teams_perm_row as i32),
        ("gap-teams-moderation", t.gap_teams_moderation as i32),
        ("gap-teams-members", t.gap_teams_members as i32),
        ("text-teams-dialog-note", t.text_teams_dialog_note as i32),
        ("radius-teams-candidates", t.radius_teams_candidates as i32),
        ("text-member-role", t.text_member_role as i32),
        ("gap-teams-tags", t.gap_teams_tags as i32),
        ("gap-teams-tags-new", t.gap_teams_tags_new as i32),
        ("radius-tag-row", t.radius_tag_row as i32),
        ("pad-tag-row-start", t.pad_tag_row_start as i32),
        ("pad-tag-row-end", t.pad_tag_row_end as i32),
        ("gap-tag-row", t.gap_tag_row as i32),
        ("text-tag-name", t.text_tag_name as i32),
        ("text-tag-count", t.text_tag_count as i32),
        ("gap-teams-tags-people", t.gap_teams_tags_people as i32),
        ("gap-teams-email", t.gap_teams_email as i32),
        ("gap-teams-email-empty", t.gap_teams_email_empty as i32),
        ("text-teams-email-intro", t.text_teams_email_intro as i32),
        ("gap-teams-email-set", t.gap_teams_email_set as i32),
        ("radius-teams-email-box", t.radius_teams_email_box as i32),
        (
            "text-teams-email-address",
            t.text_teams_email_address as i32,
        ),
        ("gap-teams-email-actions", t.gap_teams_email_actions as i32),
        ("gap-teams-email-domains", t.gap_teams_email_domains as i32),
        ("gap-teams-notify", t.gap_teams_notify as i32),
        ("gap-teams-new-team", t.gap_teams_new_team as i32),
        ("gap-teams-manage", t.gap_teams_manage as i32),
        ("gap-teams-manage-list", t.gap_teams_manage_list as i32),
        (
            "text-teams-dialog-section",
            t.text_teams_dialog_section as i32,
        ),
        ("weight-teams-dialog-section", t.weight_teams_dialog_section),
        ("text-teams-team-code", t.text_teams_team_code as i32),
        ("gap-teams-manage-code", t.gap_teams_manage_code as i32),
        ("gap-teams-manage-more", t.gap_teams_manage_more as i32),
        ("gap-teams-deleted", t.gap_teams_deleted as i32),
        ("pad-deleted-row", t.pad_deleted_row as i32),
        ("gap-deleted-row", t.gap_deleted_row as i32),
        ("text-deleted-name", t.text_deleted_name as i32),
        ("text-deleted-when", t.text_deleted_when as i32),
        ("radius-forward-dialog", t.radius_forward_dialog as i32),
        ("elev-forward-dialog", t.elev_forward_dialog as i32),
        ("pad-forward-dialog", t.pad_forward_dialog as i32),
        ("gap-forward-dialog", t.gap_forward_dialog as i32),
        ("text-forward-title", t.text_forward_title as i32),
        ("weight-forward-title", t.weight_forward_title),
        ("text-forward-label", t.text_forward_label as i32),
        (
            "radius-forward-search-box",
            t.radius_forward_search_box as i32,
        ),
        (
            "text-forward-search-input",
            t.text_forward_search_input as i32,
        ),
        (
            "text-forward-search-hint",
            t.text_forward_search_hint as i32,
        ),
        ("gap-forward-chips", t.gap_forward_chips as i32),
        ("radius-forward-chip", t.radius_forward_chip as i32),
        ("text-forward-chip", t.text_forward_chip as i32),
        (
            "text-forward-chip-remove",
            t.text_forward_chip_remove as i32,
        ),
        ("radius-forward-result", t.radius_forward_result as i32),
        ("pad-forward-result", t.pad_forward_result as i32),
        ("gap-forward-result", t.gap_forward_result as i32),
        (
            "text-forward-result-name",
            t.text_forward_result_name as i32,
        ),
        (
            "text-forward-result-mark",
            t.text_forward_result_mark as i32,
        ),
        ("radius-forward-preview", t.radius_forward_preview as i32),
        ("pad-forward-preview", t.pad_forward_preview as i32),
        ("gap-forward-preview", t.gap_forward_preview as i32),
        (
            "text-forward-preview-author",
            t.text_forward_preview_author as i32,
        ),
        (
            "weight-forward-preview-author",
            t.weight_forward_preview_author,
        ),
        (
            "text-forward-preview-text",
            t.text_forward_preview_text as i32,
        ),
        ("radius-forward-note-box", t.radius_forward_note_box as i32),
        ("text-forward-note-hint", t.text_forward_note_hint as i32),
        ("gap-forward-buttons", t.gap_forward_buttons as i32),
        ("radius-forward-cancel", t.radius_forward_cancel as i32),
        ("text-forward-cancel", t.text_forward_cancel as i32),
        ("radius-forward-send", t.radius_forward_send as i32),
        ("text-forward-send", t.text_forward_send as i32),
        ("weight-forward-send", t.weight_forward_send),
        ("radius-profile-card", t.radius_profile_card as i32),
        ("elev-profile-card", t.elev_profile_card as i32),
        ("pad-profile-card-header", t.pad_profile_card_header as i32),
        ("gap-profile-card-header", t.gap_profile_card_header as i32),
        ("gap-profile-card-name", t.gap_profile_card_name as i32),
        ("text-profile-card-name", t.text_profile_card_name as i32),
        ("weight-profile-card-name", t.weight_profile_card_name),
        ("text-profile-card-badge", t.text_profile_card_badge as i32),
        ("text-profile-tab", t.text_profile_tab as i32),
        ("weight-profile-tab-active", t.weight_profile_tab_active),
        ("weight-profile-tab", t.weight_profile_tab),
        ("radius-org-person", t.radius_org_person as i32),
        ("pad-org-person-side", t.pad_org_person_side as i32),
        ("pad-org-person-vertical", t.pad_org_person_vertical as i32),
        ("gap-org-person", t.gap_org_person as i32),
        ("text-org-person-name", t.text_org_person_name as i32),
        ("weight-org-person-name", t.weight_org_person_name),
        ("radius-profile-modal", t.radius_profile_modal as i32),
        (
            "pad-profile-modal-header",
            t.pad_profile_modal_header as i32,
        ),
        (
            "pad-profile-modal-header-end",
            t.pad_profile_modal_header_end as i32,
        ),
        (
            "gap-profile-modal-header",
            t.gap_profile_modal_header as i32,
        ),
        ("gap-profile-modal-name", t.gap_profile_modal_name as i32),
        ("text-profile-modal-name", t.text_profile_modal_name as i32),
        ("weight-profile-modal-name", t.weight_profile_modal_name),
        ("pad-profile-modal-tabs", t.pad_profile_modal_tabs as i32),
        ("gap-profile-modal-tabs", t.gap_profile_modal_tabs as i32),
        (
            "pad-profile-modal-fields",
            t.pad_profile_modal_fields as i32,
        ),
        (
            "gap-profile-modal-fields",
            t.gap_profile_modal_fields as i32,
        ),
        ("pad-org-bar-start", t.pad_org_bar_start as i32),
        ("pad-org-bar-top", t.pad_org_bar_top as i32),
        ("pad-org-bar-bottom", t.pad_org_bar_bottom as i32),
        ("gap-org-bar", t.gap_org_bar as i32),
        ("pad-org-chart", t.pad_org_chart as i32),
        ("text-org-loading", t.text_org_loading as i32),
        ("radius-org-focus-card", t.radius_org_focus_card as i32),
        ("pad-org-focus-card", t.pad_org_focus_card as i32),
        ("gap-org-focus-card", t.gap_org_focus_card as i32),
        ("gap-org-focus-header", t.gap_org_focus_header as i32),
        ("gap-org-focus-name", t.gap_org_focus_name as i32),
        ("text-org-focus-name", t.text_org_focus_name as i32),
        ("weight-org-focus-name", t.weight_org_focus_name),
        ("text-org-focus-location", t.text_org_focus_location as i32),
        ("gap-org-focus-actions", t.gap_org_focus_actions as i32),
        ("radius-org-view-profile", t.radius_org_view_profile as i32),
        ("pad-org-view-profile", t.pad_org_view_profile as i32),
        ("gap-org-view-profile", t.gap_org_view_profile as i32),
        ("text-org-view-profile", t.text_org_view_profile as i32),
        ("weight-org-view-profile", t.weight_org_view_profile),
        ("text-org-reports-count", t.text_org_reports_count as i32),
        ("gap-org-reports-head", t.gap_org_reports_head as i32),
        (
            "pad-org-reports-head-bottom",
            t.pad_org_reports_head_bottom as i32,
        ),
        ("text-org-reports-label", t.text_org_reports_label as i32),
        ("text-org-reports-name", t.text_org_reports_name as i32),
        ("weight-org-reports-name", t.weight_org_reports_name),
        ("radius-action-icon", t.radius_action_icon as i32),
        ("radius-profile-tip", t.radius_profile_tip as i32),
        ("text-profile-tip", t.text_profile_tip as i32),
        ("gap-profile-actions", t.gap_profile_actions as i32),
        ("gap-info-row", t.gap_info_row as i32),
        ("text-info-label", t.text_info_label as i32),
        ("text-info-value", t.text_info_value as i32),
        ("radius-round-icon", t.radius_round_icon as i32),
        ("gap-profile-body", t.gap_profile_body as i32),
        ("radius-profile-ooo", t.radius_profile_ooo as i32),
        ("text-profile-ooo", t.text_profile_ooo as i32),
        ("weight-profile-ooo", t.weight_profile_ooo),
        ("radius-profile-quick", t.radius_profile_quick as i32),
        ("pad-profile-quick-start", t.pad_profile_quick_start as i32),
        ("pad-profile-quick-end", t.pad_profile_quick_end as i32),
        (
            "pad-profile-quick-vertical",
            t.pad_profile_quick_vertical as i32,
        ),
        ("gap-profile-quick", t.gap_profile_quick as i32),
        (
            "text-profile-quick-input",
            t.text_profile_quick_input as i32,
        ),
        ("text-profile-quick-hint", t.text_profile_quick_hint as i32),
        ("text-profile-note", t.text_profile_note as i32),
        ("radius-profile-status", t.radius_profile_status as i32),
        ("pad-profile-status-row", t.pad_profile_status_row as i32),
        ("gap-profile-status-row", t.gap_profile_status_row as i32),
        (
            "radius-profile-status-dot",
            t.radius_profile_status_dot as i32,
        ),
        ("gap-profile-status-text", t.gap_profile_status_text as i32),
        (
            "text-profile-status-presence",
            t.text_profile_status_presence as i32,
        ),
        (
            "weight-profile-status-presence",
            t.weight_profile_status_presence,
        ),
        (
            "text-profile-status-hours",
            t.text_profile_status_hours as i32,
        ),
        ("pad-profile-status-time", t.pad_profile_status_time as i32),
        ("gap-profile-status-time", t.gap_profile_status_time as i32),
        (
            "text-profile-status-time",
            t.text_profile_status_time as i32,
        ),
        ("gap-profile-contact", t.gap_profile_contact as i32),
        ("gap-profile-heading", t.gap_profile_heading as i32),
        ("text-profile-heading", t.text_profile_heading as i32),
        ("weight-profile-heading", t.weight_profile_heading),
        (
            "radius-profile-contact-row",
            t.radius_profile_contact_row as i32,
        ),
        ("pad-profile-contact-row", t.pad_profile_contact_row as i32),
        ("gap-profile-contact-row", t.gap_profile_contact_row as i32),
        (
            "text-profile-contact-row",
            t.text_profile_contact_row as i32,
        ),
        ("text-profile-show-more", t.text_profile_show_more as i32),
        ("gap-profile-org", t.gap_profile_org as i32),
        ("gap-profile-reports", t.gap_profile_reports as i32),
        ("gap-profile-manager", t.gap_profile_manager as i32),
        (
            "text-profile-manager-label",
            t.text_profile_manager_label as i32,
        ),
        (
            "text-profile-manager-name",
            t.text_profile_manager_name as i32,
        ),
        ("weight-profile-manager-name", t.weight_profile_manager_name),
        ("text-profile-show-org", t.text_profile_show_org as i32),
        (
            "radius-teams-channel-row",
            t.radius_teams_channel_row as i32,
        ),
        (
            "pad-teams-channel-row-start",
            t.pad_teams_channel_row_start as i32,
        ),
        (
            "pad-teams-channel-row-end",
            t.pad_teams_channel_row_end as i32,
        ),
        ("gap-teams-channel-row", t.gap_teams_channel_row as i32),
        ("text-teams-channel-row", t.text_teams_channel_row as i32),
        ("radius-teams-team-head", t.radius_teams_team_head as i32),
        (
            "pad-teams-team-head-start",
            t.pad_teams_team_head_start as i32,
        ),
        ("pad-teams-team-head-end", t.pad_teams_team_head_end as i32),
        ("gap-teams-team-head", t.gap_teams_team_head as i32),
        (
            "gap-teams-team-head-text",
            t.gap_teams_team_head_text as i32,
        ),
        (
            "gap-teams-team-head-name",
            t.gap_teams_team_head_name as i32,
        ),
        (
            "text-teams-team-head-name",
            t.text_teams_team_head_name as i32,
        ),
        ("weight-teams-team-head-name", t.weight_teams_team_head_name),
        (
            "text-teams-team-head-meta",
            t.text_teams_team_head_meta as i32,
        ),
        ("text-teams-tab", t.text_teams_tab as i32),
        ("weight-teams-tab-active", t.weight_teams_tab_active),
        ("weight-teams-tab", t.weight_teams_tab),
        (
            "radius-teams-tab-underline",
            t.radius_teams_tab_underline as i32,
        ),
        ("pad-teams-discover", t.pad_teams_discover as i32),
        ("gap-teams-discover", t.gap_teams_discover as i32),
        ("gap-teams-discover-head", t.gap_teams_discover_head as i32),
        ("gap-teams-discover-list", t.gap_teams_discover_list as i32),
        (
            "radius-teams-discover-card",
            t.radius_teams_discover_card as i32,
        ),
        ("pad-teams-discover-card", t.pad_teams_discover_card as i32),
        ("gap-teams-discover-card", t.gap_teams_discover_card as i32),
        (
            "text-teams-discover-name",
            t.text_teams_discover_name as i32,
        ),
        ("weight-teams-discover-name", t.weight_teams_discover_name),
        (
            "text-teams-discover-desc",
            t.text_teams_discover_desc as i32,
        ),
        ("pad-teams-pending", t.pad_teams_pending as i32),
        ("gap-teams-pending", t.gap_teams_pending as i32),
        (
            "radius-teams-request-card",
            t.radius_teams_request_card as i32,
        ),
        ("pad-teams-request-card", t.pad_teams_request_card as i32),
        ("gap-teams-request-card", t.gap_teams_request_card as i32),
        ("text-teams-request-name", t.text_teams_request_name as i32),
        ("weight-teams-request-name", t.weight_teams_request_name),
        ("text-teams-request-note", t.text_teams_request_note as i32),
        ("pad-teams-analytics", t.pad_teams_analytics as i32),
        ("gap-teams-analytics", t.gap_teams_analytics as i32),
        ("radius-teams-stat", t.radius_teams_stat as i32),
        ("pad-teams-stat-side", t.pad_teams_stat_side as i32),
        ("text-teams-stat-label", t.text_teams_stat_label as i32),
        ("text-teams-stat-value", t.text_teams_stat_value as i32),
        ("weight-teams-stat-value", t.weight_teams_stat_value),
        ("pad-teams-communities", t.pad_teams_communities as i32),
        ("gap-teams-communities", t.gap_teams_communities as i32),
        (
            "gap-teams-communities-list",
            t.gap_teams_communities_list as i32,
        ),
        (
            "radius-teams-community-card",
            t.radius_teams_community_card as i32,
        ),
        (
            "pad-teams-community-card",
            t.pad_teams_community_card as i32,
        ),
        (
            "gap-teams-community-card",
            t.gap_teams_community_card as i32,
        ),
        (
            "text-teams-community-name",
            t.text_teams_community_name as i32,
        ),
        ("weight-teams-community-name", t.weight_teams_community_name),
        (
            "text-teams-community-meta",
            t.text_teams_community_meta as i32,
        ),
        (
            "gap-teams-community-back",
            t.gap_teams_community_back as i32,
        ),
        (
            "text-teams-community-title",
            t.text_teams_community_title as i32,
        ),
        (
            "weight-teams-community-title",
            t.weight_teams_community_title,
        ),
        (
            "text-teams-community-note",
            t.text_teams_community_note as i32,
        ),
        ("gap-teams-posts", t.gap_teams_posts as i32),
        ("radius-teams-post", t.radius_teams_post as i32),
        ("text-teams-post-sender", t.text_teams_post_sender as i32),
        ("weight-teams-post-sender", t.weight_teams_post_sender),
        ("text-teams-post-time", t.text_teams_post_time as i32),
        ("text-teams-post-text", t.text_teams_post_text as i32),
        ("text-teams-post-likes", t.text_teams_post_likes as i32),
        ("pad-teams-page-side", t.pad_teams_page_side as i32),
        ("gap-teams-header", t.gap_teams_header as i32),
        ("text-teams-header-title", t.text_teams_header_title as i32),
        ("weight-teams-header-title", t.weight_teams_header_title),
        ("pad-teams-tabs-start", t.pad_teams_tabs_start as i32),
        ("gap-teams-tabs", t.gap_teams_tabs as i32),
        ("pad-teams-banner-start", t.pad_teams_banner_start as i32),
        ("pad-teams-banner-end", t.pad_teams_banner_end as i32),
        ("gap-teams-banner", t.gap_teams_banner as i32),
        ("text-teams-banner", t.text_teams_banner as i32),
        ("text-teams-notice", t.text_teams_notice as i32),
        ("gap-teams-toolbar", t.gap_teams_toolbar as i32),
        ("pad-teams-list", t.pad_teams_list as i32),
        ("gap-teams-list", t.gap_teams_list as i32),
        ("pad-teams-menu", t.pad_teams_menu as i32),
        ("radius-storyline-button", t.radius_storyline_button as i32),
        ("text-storyline-button", t.text_storyline_button as i32),
        ("radius-storyline-tip", t.radius_storyline_tip as i32),
        ("text-storyline-tip", t.text_storyline_tip as i32),
        ("text-storyline-count", t.text_storyline_count as i32),
        ("pad-storyline-page", t.pad_storyline_page as i32),
        ("gap-storyline-page", t.gap_storyline_page as i32),
        ("pad-storyline-card", t.pad_storyline_card as i32),
        ("gap-storyline-card", t.gap_storyline_card as i32),
        ("gap-storyline-card-text", t.gap_storyline_card_text as i32),
        ("text-storyline-name", t.text_storyline_name as i32),
        ("weight-storyline-name", t.weight_storyline_name),
        ("gap-storyline-counts", t.gap_storyline_counts as i32),
        ("pad-storyline-compose", t.pad_storyline_compose as i32),
        ("gap-storyline-compose", t.gap_storyline_compose as i32),
        (
            "gap-storyline-compose-row",
            t.gap_storyline_compose_row as i32,
        ),
        ("text-storyline-note", t.text_storyline_note as i32),
        ("gap-storyline-posts", t.gap_storyline_posts as i32),
        ("text-storyline-loading", t.text_storyline_loading as i32),
        ("text-storyline-heading", t.text_storyline_heading as i32),
        ("text-storyline-empty", t.text_storyline_empty as i32),
        ("gap-tab-dialog", t.gap_tab_dialog as i32),
        ("text-tab-dialog-title", t.text_tab_dialog_title as i32),
        ("weight-tab-dialog-title", t.weight_tab_dialog_title),
        ("text-tab-dialog-note", t.text_tab_dialog_note as i32),
        ("gap-tab-add-kind", t.gap_tab_add_kind as i32),
        ("radius-tab-app-list", t.radius_tab_app_list as i32),
        ("text-tab-app-name", t.text_tab_app_name as i32),
        ("text-tab-apps-empty", t.text_tab_apps_empty as i32),
        ("text-tab-field-label", t.text_tab_field_label as i32),
        ("radius-tab-field", t.radius_tab_field as i32),
        ("text-tab-field-input", t.text_tab_field_input as i32),
        ("text-tab-field-error", t.text_tab_field_error as i32),
        ("gap-tab-dialog-buttons", t.gap_tab_dialog_buttons as i32),
        ("gap-tab-chip", t.gap_tab_chip as i32),
        ("text-tab-chip", t.text_tab_chip as i32),
        ("pad-tab-menu", t.pad_tab_menu as i32),
        (
            "radius-participants-panel",
            t.radius_participants_panel as i32,
        ),
        ("elev-participants-panel", t.elev_participants_panel as i32),
        ("pad-participants-panel", t.pad_participants_panel as i32),
        ("gap-participants-panel", t.gap_participants_panel as i32),
        ("text-participants-title", t.text_participants_title as i32),
        ("weight-participants-title", t.weight_participants_title),
        ("gap-participants-add", t.gap_participants_add as i32),
        (
            "radius-participants-search",
            t.radius_participants_search as i32,
        ),
        (
            "text-participants-search",
            t.text_participants_search as i32,
        ),
        (
            "pad-participants-days-start",
            t.pad_participants_days_start as i32,
        ),
        ("gap-participants-days", t.gap_participants_days as i32),
        ("radius-participants-row", t.radius_participants_row as i32),
        (
            "pad-participants-row-start",
            t.pad_participants_row_start as i32,
        ),
        ("gap-participants-row", t.gap_participants_row as i32),
        ("text-participants-name", t.text_participants_name as i32),
        (
            "text-participants-subtitle",
            t.text_participants_subtitle as i32,
        ),
        ("gap-participants-list", t.gap_participants_list as i32),
        (
            "gap-participants-photo-row",
            t.gap_participants_photo_row as i32,
        ),
        (
            "radius-participants-button",
            t.radius_participants_button as i32,
        ),
        (
            "text-participants-button",
            t.text_participants_button as i32,
        ),
        ("weight-participants-button", t.weight_participants_button),
        (
            "pad-participants-row-end-leave",
            t.pad_participants_row_end_leave as i32,
        ),
        ("gap-participants-leave", t.gap_participants_leave as i32),
        (
            "text-participants-leave-body",
            t.text_participants_leave_body as i32,
        ),
        (
            "gap-participants-leave-buttons",
            t.gap_participants_leave_buttons as i32,
        ),
        (
            "pad-new-chat-title-start",
            t.pad_new_chat_title_start as i32,
        ),
        ("pad-new-chat-title-end", t.pad_new_chat_title_end as i32),
        ("text-new-chat-title", t.text_new_chat_title as i32),
        ("weight-new-chat-title", t.weight_new_chat_title),
        ("text-new-chat-to-label", t.text_new_chat_to_label as i32),
        ("radius-new-chat-chip", t.radius_new_chat_chip as i32),
        ("text-new-chat-chip", t.text_new_chat_chip as i32),
        (
            "text-new-chat-chip-remove",
            t.text_new_chat_chip_remove as i32,
        ),
        ("text-new-chat-to-input", t.text_new_chat_to_input as i32),
        ("pad-new-chat-name-side", t.pad_new_chat_name_side as i32),
        (
            "pad-new-chat-name-vertical",
            t.pad_new_chat_name_vertical as i32,
        ),
        ("radius-new-chat-name", t.radius_new_chat_name as i32),
        ("text-new-chat-name", t.text_new_chat_name as i32),
        ("text-new-chat-hint", t.text_new_chat_hint as i32),
        ("pad-new-chat-results", t.pad_new_chat_results as i32),
        ("radius-new-chat-result", t.radius_new_chat_result as i32),
        (
            "pad-new-chat-result-start",
            t.pad_new_chat_result_start as i32,
        ),
        ("gap-new-chat-result", t.gap_new_chat_result as i32),
        (
            "text-new-chat-result-name",
            t.text_new_chat_result_name as i32,
        ),
        (
            "text-new-chat-result-subtitle",
            t.text_new_chat_result_subtitle as i32,
        ),
        ("pad-new-chat-compose", t.pad_new_chat_compose as i32),
        ("gap-new-chat-compose", t.gap_new_chat_compose as i32),
        ("radius-new-chat-message", t.radius_new_chat_message as i32),
        ("text-new-chat-message", t.text_new_chat_message as i32),
        ("radius-new-chat-send", t.radius_new_chat_send as i32),
        ("text-new-chat-send", t.text_new_chat_send as i32),
        ("pad-details-title-start", t.pad_details_title_start as i32),
        ("pad-details-title-end", t.pad_details_title_end as i32),
        ("text-details-title", t.text_details_title as i32),
        ("weight-details-title", t.weight_details_title),
        (
            "pad-details-subtitle-side",
            t.pad_details_subtitle_side as i32,
        ),
        ("text-details-subtitle", t.text_details_subtitle as i32),
        (
            "pad-details-entries-side",
            t.pad_details_entries_side as i32,
        ),
        ("text-details-section", t.text_details_section as i32),
        ("text-details-empty", t.text_details_empty as i32),
        ("pad-details-shared-side", t.pad_details_shared_side as i32),
        ("text-details-shared", t.text_details_shared as i32),
        ("weight-details-shared", t.weight_details_shared),
        ("text-details-see-all", t.text_details_see_all as i32),
        ("pad-details-none-start", t.pad_details_none_start as i32),
        ("text-details-none", t.text_details_none as i32),
        ("pad-chat-note-side", t.pad_chat_note_side as i32),
        ("gap-chat-note", t.gap_chat_note as i32),
        ("text-chat-note-title", t.text_chat_note_title as i32),
        ("weight-chat-note-title", t.weight_chat_note_title),
        ("text-chat-note-hint", t.text_chat_note_hint as i32),
        ("radius-chat-note-box", t.radius_chat_note_box as i32),
        ("text-chat-note-input", t.text_chat_note_input as i32),
        ("pad-reader-bar-start", t.pad_reader_bar_start as i32),
        ("pad-reader-bar-end", t.pad_reader_bar_end as i32),
        ("gap-reader-bar", t.gap_reader_bar as i32),
        ("text-reader-title", t.text_reader_title as i32),
        ("weight-reader-title", t.weight_reader_title),
        ("pad-reader-page-top", t.pad_reader_page_top as i32),
        ("pad-reader-page-bottom", t.pad_reader_page_bottom as i32),
        ("pad-reader-page-min", t.pad_reader_page_min as i32),
        ("size-reader-column", t.size_reader_column as i32),
        ("gap-reader-page", t.gap_reader_page as i32),
        ("text-reader-meta", t.text_reader_meta as i32),
        ("pad-shared-row-start", t.pad_shared_row_start as i32),
        (
            "pad-shared-row-end-compact",
            t.pad_shared_row_end_compact as i32,
        ),
        ("pad-shared-row-end", t.pad_shared_row_end as i32),
        ("gap-shared-row", t.gap_shared_row as i32),
        ("radius-shared-ext-tile", t.radius_shared_ext_tile as i32),
        ("text-shared-ext", t.text_shared_ext as i32),
        ("weight-shared-ext", t.weight_shared_ext),
        ("text-shared-name", t.text_shared_name as i32),
        ("text-shared-meta", t.text_shared_meta as i32),
        ("text-shared-column", t.text_shared_column as i32),
        ("radius-shared-button", t.radius_shared_button as i32),
        ("text-shared-button", t.text_shared_button as i32),
        ("pad-shared-page-side", t.pad_shared_page_side as i32),
        ("pad-shared-page-top", t.pad_shared_page_top as i32),
        ("gap-shared-page", t.gap_shared_page as i32),
        ("gap-shared-toolbar", t.gap_shared_toolbar as i32),
        ("radius-shared-keyword", t.radius_shared_keyword as i32),
        ("text-shared-keyword", t.text_shared_keyword as i32),
        ("weight-shared-button", t.weight_shared_button),
        ("text-shared-note", t.text_shared_note as i32),
        ("pad-shared-head-start", t.pad_shared_head_start as i32),
        ("pad-shared-head-end", t.pad_shared_head_end as i32),
        ("gap-shared-head", t.gap_shared_head as i32),
        ("text-shared-head", t.text_shared_head as i32),
        ("weight-shared-head", t.weight_shared_head),
        ("text-shared-empty", t.text_shared_empty as i32),
        ("radius-shared-menu", t.radius_shared_menu as i32),
        ("elev-shared-menu", t.elev_shared_menu as i32),
        ("pad-shared-menu", t.pad_shared_menu as i32),
        ("gap-shared-prompt", t.gap_shared_prompt as i32),
        (
            "text-shared-prompt-title",
            t.text_shared_prompt_title as i32,
        ),
        ("weight-shared-prompt-title", t.weight_shared_prompt_title),
        ("text-shared-prompt-note", t.text_shared_prompt_note as i32),
        (
            "text-shared-prompt-label",
            t.text_shared_prompt_label as i32,
        ),
        (
            "radius-shared-prompt-field",
            t.radius_shared_prompt_field as i32,
        ),
        (
            "text-shared-prompt-input",
            t.text_shared_prompt_input as i32,
        ),
        (
            "text-shared-prompt-error",
            t.text_shared_prompt_error as i32,
        ),
        (
            "gap-shared-prompt-buttons",
            t.gap_shared_prompt_buttons as i32,
        ),
        (
            "radius-shared-prompt-button",
            t.radius_shared_prompt_button as i32,
        ),
        (
            "text-shared-prompt-button",
            t.text_shared_prompt_button as i32,
        ),
        ("weight-shared-prompt-button", t.weight_shared_prompt_button),
        ("radius-media-link-card", t.radius_media_link_card as i32),
        ("pad-media-link-card", t.pad_media_link_card as i32),
        ("gap-media-link-card", t.gap_media_link_card as i32),
        ("text-media-link-url", t.text_media_link_url as i32),
        ("text-media-link-title", t.text_media_link_title as i32),
        ("weight-media-link-title", t.weight_media_link_title),
        (
            "text-media-link-description",
            t.text_media_link_description as i32,
        ),
        (
            "text-media-viewer-message",
            t.text_media_viewer_message as i32,
        ),
        (
            "pad-media-viewer-bar-start",
            t.pad_media_viewer_bar_start as i32,
        ),
        (
            "pad-media-viewer-bar-end",
            t.pad_media_viewer_bar_end as i32,
        ),
        ("gap-media-viewer-bar", t.gap_media_viewer_bar as i32),
        ("text-media-viewer-title", t.text_media_viewer_title as i32),
        ("weight-media-viewer-title", t.weight_media_viewer_title),
        ("text-media-viewer-count", t.text_media_viewer_count as i32),
        ("text-media-viewer-zoom", t.text_media_viewer_zoom as i32),
        (
            "radius-media-viewer-arrow",
            t.radius_media_viewer_arrow as i32,
        ),
        (
            "radius-media-viewer-status",
            t.radius_media_viewer_status as i32,
        ),
        (
            "text-media-viewer-status",
            t.text_media_viewer_status as i32,
        ),
        ("size-look-sheet", t.size_look_sheet as i32),
        ("pad-look-sheet", t.pad_look_sheet as i32),
        ("gap-look-sheet", t.gap_look_sheet as i32),
        ("elev-look-sheet", t.elev_look_sheet as i32),
        ("text-look-sheet-title", t.text_look_sheet_title as i32),
        ("weight-look-sheet-title", t.weight_look_sheet_title),
        ("gap-look-status", t.gap_look_status as i32),
        ("gap-look-group", t.gap_look_group as i32),
        ("text-look-group", t.text_look_group as i32),
        ("weight-look-group", t.weight_look_group),
        ("size-look-row-label", t.size_look_row_label as i32),
        ("gap-look-row", t.gap_look_row as i32),
        ("text-look-row-label", t.text_look_row_label as i32),
        ("radius-look-segment", t.radius_look_segment as i32),
        ("pad-look-segment", t.pad_look_segment as i32),
        ("text-look-segment", t.text_look_segment as i32),
        ("line-card", t.line_card as i32),
        ("line-bubble", t.line_bubble as i32),
        ("line-menu", t.line_menu as i32),
        ("line-dialog", t.line_dialog as i32),
        ("line-composer", t.line_composer as i32),
        ("radius-cal-event", t.radius_cal_event as i32),
        ("pad-cal-event-start", t.pad_cal_event_start as i32),
        ("pad-cal-event-end", t.pad_cal_event_end as i32),
        ("pad-cal-event-top", t.pad_cal_event_top as i32),
        (
            "pad-cal-event-top-compact",
            t.pad_cal_event_top_compact as i32,
        ),
        ("gap-cal-event", t.gap_cal_event as i32),
        ("text-cal-event-title", t.text_cal_event_title as i32),
        ("weight-cal-event-title", t.weight_cal_event_title),
        ("text-cal-event-detail", t.text_cal_event_detail as i32),
        ("gap-cal-event-icons", t.gap_cal_event_icons as i32),
        ("pad-cal-event-icons-top", t.pad_cal_event_icons_top as i32),
        (
            "pad-cal-event-icons-top-compact",
            t.pad_cal_event_icons_top_compact as i32,
        ),
        (
            "text-cal-grid-zone-title",
            t.text_cal_grid_zone_title as i32,
        ),
        ("gap-cal-day-head", t.gap_cal_day_head as i32),
        ("text-cal-day-head-name", t.text_cal_day_head_name as i32),
        ("radius-cal-today-marker", t.radius_cal_today_marker as i32),
        ("weight-cal-day-head-number", t.weight_cal_day_head_number),
        ("weight-cal-day-head-today", t.weight_cal_day_head_today),
        (
            "text-cal-day-head-number",
            t.text_cal_day_head_number as i32,
        ),
        ("text-cal-hour-label", t.text_cal_hour_label as i32),
        ("radius-cal-ghost", t.radius_cal_ghost as i32),
        ("weight-cal-ghost-time", t.weight_cal_ghost_time),
        ("text-cal-ghost-time", t.text_cal_ghost_time as i32),
        ("radius-cal-now-dot", t.radius_cal_now_dot as i32),
        ("radius-cal-empty", t.radius_cal_empty as i32),
        ("text-cal-month-head-day", t.text_cal_month_head_day as i32),
        (
            "text-cal-month-week-number",
            t.text_cal_month_week_number as i32,
        ),
        ("pad-cal-month-cell", t.pad_cal_month_cell as i32),
        ("gap-cal-month-cell", t.gap_cal_month_cell as i32),
        ("radius-cal-month-today", t.radius_cal_month_today as i32),
        ("weight-cal-month-day", t.weight_cal_month_day),
        ("weight-cal-month-today", t.weight_cal_month_today),
        (
            "text-cal-month-day-number",
            t.text_cal_month_day_number as i32,
        ),
        ("radius-cal-month-dot", t.radius_cal_month_dot as i32),
        ("text-cal-month-item", t.text_cal_month_item as i32),
        ("weight-cal-month-more", t.weight_cal_month_more),
        ("text-cal-month-more", t.text_cal_month_more as i32),
        ("pad-cal-mini", t.pad_cal_mini as i32),
        ("gap-cal-mini-head", t.gap_cal_mini_head as i32),
        ("weight-cal-mini-title", t.weight_cal_mini_title),
        ("text-cal-mini-title", t.text_cal_mini_title as i32),
        ("text-cal-mini-weekday", t.text_cal_mini_weekday as i32),
        (
            "text-cal-mini-week-number",
            t.text_cal_mini_week_number as i32,
        ),
        ("radius-cal-mini-day", t.radius_cal_mini_day as i32),
        ("text-cal-mini-day", t.text_cal_mini_day as i32),
        ("pad-cal-pane-side", t.pad_cal_pane_side as i32),
        ("gap-cal-list", t.gap_cal_list as i32),
        ("gap-cal-list-head", t.gap_cal_list_head as i32),
        ("text-cal-list-head", t.text_cal_list_head as i32),
        ("text-cal-list-group", t.text_cal_list_group as i32),
        ("pad-cal-pane-top", t.pad_cal_pane_top as i32),
        ("gap-cal-pane", t.gap_cal_pane as i32),
        ("gap-cal-pane-row", t.gap_cal_pane_row as i32),
        ("text-cal-pane-label", t.text_cal_pane_label as i32),
        ("gap-cal-pane-days", t.gap_cal_pane_days as i32),
        (
            "text-cal-pane-days-count",
            t.text_cal_pane_days_count as i32,
        ),
        ("pad-cal-toolbar-side", t.pad_cal_toolbar_side as i32),
        (
            "pad-cal-toolbar-side-tight",
            t.pad_cal_toolbar_side_tight as i32,
        ),
        ("gap-cal-toolbar", t.gap_cal_toolbar as i32),
        ("gap-cal-toolbar-tight", t.gap_cal_toolbar_tight as i32),
        ("gap-cal-title", t.gap_cal_title as i32),
        ("weight-cal-title", t.weight_cal_title),
        ("text-cal-title", t.text_cal_title as i32),
        ("text-cal-title-tight", t.text_cal_title_tight as i32),
        ("text-cal-title-chevron", t.text_cal_title_chevron as i32),
        ("text-cal-status", t.text_cal_status as i32),
        ("gap-cal-toolbar-views", t.gap_cal_toolbar_views as i32),
        ("pad-cal-menu", t.pad_cal_menu as i32),
        ("pad-cal-banner-start", t.pad_cal_banner_start as i32),
        ("pad-cal-banner-end", t.pad_cal_banner_end as i32),
        ("gap-cal-banner", t.gap_cal_banner as i32),
        ("weight-cal-banner", t.weight_cal_banner),
        ("text-cal-banner", t.text_cal_banner as i32),
        ("radius-cal-banner-join", t.radius_cal_banner_join as i32),
        ("weight-cal-banner-join", t.weight_cal_banner_join),
        ("text-cal-banner-join", t.text_cal_banner_join as i32),
        ("pad-cal-range", t.pad_cal_range as i32),
        ("weight-cal-range-title", t.weight_cal_range_title),
        ("text-cal-range-title", t.text_cal_range_title as i32),
        ("text-cal-range-weekday", t.text_cal_range_weekday as i32),
        ("radius-cal-range-day", t.radius_cal_range_day as i32),
        ("text-cal-range-day", t.text_cal_range_day as i32),
        ("text-cal-range-note", t.text_cal_range_note as i32),
        ("pad-cal-filters", t.pad_cal_filters as i32),
        ("gap-cal-filters", t.gap_cal_filters as i32),
        ("weight-cal-filters-title", t.weight_cal_filters_title),
        ("text-cal-filters-title", t.text_cal_filters_title as i32),
        ("text-cal-filters-group", t.text_cal_filters_group as i32),
        ("pad-cal-saved-views", t.pad_cal_saved_views as i32),
        ("gap-cal-saved-views", t.gap_cal_saved_views as i32),
        (
            "text-cal-saved-views-title",
            t.text_cal_saved_views_title as i32,
        ),
        (
            "text-cal-work-location-title",
            t.text_cal_work_location_title as i32,
        ),
        ("gap-cal-prompt", t.gap_cal_prompt as i32),
        ("weight-cal-dialog-title", t.weight_cal_dialog_title),
        ("text-cal-dialog-title", t.text_cal_dialog_title as i32),
        ("text-cal-prompt-message", t.text_cal_prompt_message as i32),
        ("gap-cal-prompt-label", t.gap_cal_prompt_label as i32),
        ("text-cal-prompt-label", t.text_cal_prompt_label as i32),
        ("text-cal-prompt-error", t.text_cal_prompt_error as i32),
        ("gap-cal-prompt-buttons", t.gap_cal_prompt_buttons as i32),
        ("gap-cal-meet-link", t.gap_cal_meet_link as i32),
        ("text-cal-meet-link", t.text_cal_meet_link as i32),
        (
            "gap-cal-meet-link-buttons",
            t.gap_cal_meet_link_buttons as i32,
        ),
        ("pad-cal-settings", t.pad_cal_settings as i32),
        ("gap-cal-settings", t.gap_cal_settings as i32),
        ("text-cal-settings-label", t.text_cal_settings_label as i32),
        ("gap-cal-settings-days", t.gap_cal_settings_days as i32),
        ("gap-cal-settings-hours", t.gap_cal_settings_hours as i32),
        ("text-cal-settings-to", t.text_cal_settings_to as i32),
        ("gap-cal-settings-zone", t.gap_cal_settings_zone as i32),
        ("text-cal-settings-zone", t.text_cal_settings_zone as i32),
        ("text-cal-settings-error", t.text_cal_settings_error as i32),
        (
            "gap-cal-settings-buttons",
            t.gap_cal_settings_buttons as i32,
        ),
        ("pad-cal-share", t.pad_cal_share as i32),
        ("gap-cal-share", t.gap_cal_share as i32),
        ("text-cal-share-note", t.text_cal_share_note as i32),
        ("gap-cal-share-list", t.gap_cal_share_list as i32),
        ("gap-cal-share-person", t.gap_cal_share_person as i32),
        (
            "gap-cal-share-person-row",
            t.gap_cal_share_person_row as i32,
        ),
        ("text-cal-share-person", t.text_cal_share_person as i32),
        ("gap-cal-share-roles", t.gap_cal_share_roles as i32),
        ("gap-cal-actions", t.gap_cal_actions as i32),
        ("gap-cal-actions-row", t.gap_cal_actions_row as i32),
        ("gap-cal-actions-respond", t.gap_cal_actions_respond as i32),
        ("gap-cal-summary", t.gap_cal_summary as i32),
        ("gap-cal-summary-when", t.gap_cal_summary_when as i32),
        ("text-cal-summary", t.text_cal_summary as i32),
        ("gap-cal-peek", t.gap_cal_peek as i32),
        ("gap-cal-peek-title", t.gap_cal_peek_title as i32),
        ("weight-cal-peek-title", t.weight_cal_peek_title),
        ("text-cal-peek-title", t.text_cal_peek_title as i32),
        ("pad-cal-full", t.pad_cal_full as i32),
        ("gap-cal-full", t.gap_cal_full as i32),
        ("weight-cal-full-title", t.weight_cal_full_title),
        ("text-cal-full-title", t.text_cal_full_title as i32),
        ("gap-cal-full-body", t.gap_cal_full_body as i32),
        ("text-cal-full-body", t.text_cal_full_body as i32),
        ("gap-cal-full-section", t.gap_cal_full_section as i32),
        ("weight-cal-full-heading", t.weight_cal_full_heading),
        ("text-cal-full-heading", t.text_cal_full_heading as i32),
        ("gap-cal-full-list", t.gap_cal_full_list as i32),
        ("gap-cal-full-row", t.gap_cal_full_row as i32),
        ("radius-cal-response-dot", t.radius_cal_response_dot as i32),
        ("text-cal-full-note", t.text_cal_full_note as i32),
        ("radius-cal-attachment", t.radius_cal_attachment as i32),
        (
            "pad-cal-attachment-start",
            t.pad_cal_attachment_start as i32,
        ),
        ("gap-cal-attachment", t.gap_cal_attachment as i32),
        ("radius-cal-scheduler", t.radius_cal_scheduler as i32),
        ("text-cal-scheduler-hour", t.text_cal_scheduler_hour as i32),
        ("text-cal-scheduler-name", t.text_cal_scheduler_name as i32),
        ("text-cal-scheduler-note", t.text_cal_scheduler_note as i32),
        (
            "radius-cal-scheduler-cell",
            t.radius_cal_scheduler_cell as i32,
        ),
        (
            "radius-cal-scheduler-pick",
            t.radius_cal_scheduler_pick as i32,
        ),
        ("gap-cal-labeled", t.gap_cal_labeled as i32),
        ("text-cal-form-label", t.text_cal_form_label as i32),
        ("text-cal-form-error", t.text_cal_form_error as i32),
        ("gap-cal-stepper", t.gap_cal_stepper as i32),
        ("text-cal-stepper-value", t.text_cal_stepper_value as i32),
        ("gap-cal-repeat", t.gap_cal_repeat as i32),
        ("text-cal-form-hint", t.text_cal_form_hint as i32),
        ("gap-cal-repeat-row", t.gap_cal_repeat_row as i32),
        ("text-cal-repeat-label", t.text_cal_repeat_label as i32),
        ("gap-cal-repeat-days", t.gap_cal_repeat_days as i32),
        ("radius-cal-rooms", t.radius_cal_rooms as i32),
        ("pad-cal-rooms", t.pad_cal_rooms as i32),
        ("gap-cal-rooms", t.gap_cal_rooms as i32),
        ("gap-cal-rooms-lists", t.gap_cal_rooms_lists as i32),
        ("text-cal-rooms-note", t.text_cal_rooms_note as i32),
        ("radius-cal-room-row", t.radius_cal_room_row as i32),
        ("pad-cal-room-row-side", t.pad_cal_room_row_side as i32),
        ("gap-cal-room-row", t.gap_cal_room_row as i32),
        ("text-cal-room-name", t.text_cal_room_name as i32),
        ("text-cal-room-detail", t.text_cal_room_detail as i32),
        ("weight-cal-room-status", t.weight_cal_room_status),
        ("text-cal-room-status", t.text_cal_room_status as i32),
        ("pad-cal-form", t.pad_cal_form as i32),
        ("gap-cal-form", t.gap_cal_form as i32),
        ("gap-cal-form-head", t.gap_cal_form_head as i32),
        ("weight-cal-form-title", t.weight_cal_form_title),
        ("text-cal-form-title", t.text_cal_form_title as i32),
        ("radius-cal-form-error", t.radius_cal_form_error as i32),
        ("pad-cal-form-error", t.pad_cal_form_error as i32),
        ("pad-cal-form-error-side", t.pad_cal_form_error_side as i32),
        (
            "text-cal-form-error-banner",
            t.text_cal_form_error_banner as i32,
        ),
        ("gap-cal-form-checks", t.gap_cal_form_checks as i32),
        ("gap-cal-form-buttons", t.gap_cal_form_buttons as i32),
        ("gap-cal-sched", t.gap_cal_sched as i32),
        ("gap-cal-sched-row", t.gap_cal_sched_row as i32),
        ("text-cal-form-note", t.text_cal_form_note as i32),
        ("gap-cal-sched-suggest", t.gap_cal_sched_suggest as i32),
        ("radius-recording-menu", t.radius_recording_menu as i32),
        ("elev-recording-menu", t.elev_recording_menu as i32),
        (
            "text-recording-menu-item",
            t.text_recording_menu_item as i32,
        ),
        ("radius-meeting-card", t.radius_meeting_card as i32),
        ("pad-meeting-card", t.pad_meeting_card as i32),
        ("pad-meeting-card-slim", t.pad_meeting_card_slim as i32),
        ("gap-meeting-card", t.gap_meeting_card as i32),
        ("gap-meeting-card-head", t.gap_meeting_card_head as i32),
        (
            "radius-meeting-card-icon",
            t.radius_meeting_card_icon as i32,
        ),
        ("gap-meeting-card-text", t.gap_meeting_card_text as i32),
        ("text-meeting-card-title", t.text_meeting_card_title as i32),
        (
            "text-meeting-card-title-slim",
            t.text_meeting_card_title_slim as i32,
        ),
        ("weight-meeting-card-title", t.weight_meeting_card_title),
        (
            "text-meeting-card-detail",
            t.text_meeting_card_detail as i32,
        ),
        ("gap-meeting-card-people", t.gap_meeting_card_people as i32),
        ("text-meeting-card-more", t.text_meeting_card_more as i32),
        (
            "gap-meeting-options-group",
            t.gap_meeting_options_group as i32,
        ),
        (
            "text-meeting-options-heading",
            t.text_meeting_options_heading as i32,
        ),
        (
            "weight-meeting-options-heading",
            t.weight_meeting_options_heading,
        ),
        ("gap-meeting-options", t.gap_meeting_options as i32),
        (
            "text-meeting-options-note",
            t.text_meeting_options_note as i32,
        ),
        (
            "radius-meeting-options-error",
            t.radius_meeting_options_error as i32,
        ),
        (
            "text-meeting-options-error",
            t.text_meeting_options_error as i32,
        ),
        (
            "text-meeting-options-hint",
            t.text_meeting_options_hint as i32,
        ),
        (
            "gap-meeting-options-groups",
            t.gap_meeting_options_groups as i32,
        ),
        (
            "gap-meeting-options-switches",
            t.gap_meeting_options_switches as i32,
        ),
        (
            "gap-meeting-options-buttons",
            t.gap_meeting_options_buttons as i32,
        ),
        ("pad-jump-date", t.pad_jump_date as i32),
        ("gap-jump-date", t.gap_jump_date as i32),
        ("text-jump-date-error", t.text_jump_date_error as i32),
        ("gap-jump-date-shortcuts", t.gap_jump_date_shortcuts as i32),
        ("gap-jump-date-buttons", t.gap_jump_date_buttons as i32),
        ("radius-remind-panel", t.radius_remind_panel as i32),
        ("elev-remind-panel", t.elev_remind_panel as i32),
        ("pad-remind", t.pad_remind as i32),
        ("gap-remind", t.gap_remind as i32),
        ("gap-remind-head", t.gap_remind_head as i32),
        ("weight-remind-title", t.weight_remind_title),
        ("text-remind-title", t.text_remind_title as i32),
        ("gap-remind-list", t.gap_remind_list as i32),
        ("text-remind-empty", t.text_remind_empty as i32),
        ("radius-remind-row", t.radius_remind_row as i32),
        ("pad-remind-row", t.pad_remind_row as i32),
        ("gap-remind-row", t.gap_remind_row as i32),
        ("gap-remind-row-text", t.gap_remind_row_text as i32),
        ("text-remind-when", t.text_remind_when as i32),
        ("text-remind-text", t.text_remind_text as i32),
        ("text-remind-heading", t.text_remind_heading as i32),
        ("weight-remind-heading", t.weight_remind_heading),
        ("radius-remind-snoozed", t.radius_remind_snoozed as i32),
        ("text-remind-until", t.text_remind_until as i32),
        ("pad-no-calendar", t.pad_no_calendar as i32),
        ("gap-no-calendar", t.gap_no_calendar as i32),
        ("text-no-calendar-title", t.text_no_calendar_title as i32),
        ("weight-no-calendar-title", t.weight_no_calendar_title),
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
    t.set_motion_pct(i32::from(lk.style.motion.0));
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
        super::look::push_look(w, c);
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
    // The Customize sheet's notes follow high contrast and Reduce motion.
    super::look::push_look(w, c);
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
