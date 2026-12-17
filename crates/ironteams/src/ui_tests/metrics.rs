//! The `Metrics` and `Shell` globals before any look is applied hold the classic values, so a
//! window drawn first, and every test that skips `apply_look`, look like the app does today.

use super::*;
use crate::{Edge, Metrics, Shell};

#[test]
fn metrics_default_to_classic() {
    let app = new_window();
    let v = app.global::<Metrics>().get_v();
    let c = appearance::Metrics::classic();
    assert_eq!(v.radius_button, c.radius_button, "radius_button");
    assert_eq!(
        v.radius_button_stacked, c.radius_button_stacked,
        "radius_button_stacked"
    );
    assert_eq!(
        v.radius_focus_ring, c.radius_focus_ring,
        "radius_focus_ring"
    );
    assert_eq!(v.radius_tooltip, c.radius_tooltip, "radius_tooltip");
    assert_eq!(v.radius_input, c.radius_input, "radius_input");
    assert_eq!(v.radius_swatch, c.radius_swatch, "radius_swatch");
    assert_eq!(v.radius_checkbox, c.radius_checkbox, "radius_checkbox");
    assert_eq!(v.radius_list_row, c.radius_list_row, "radius_list_row");
    assert_eq!(
        v.radius_list_row_icon, c.radius_list_row_icon,
        "radius_list_row_icon"
    );
    assert_eq!(v.radius_menu_item, c.radius_menu_item, "radius_menu_item");
    assert_eq!(
        v.radius_menu_item_share, c.radius_menu_item_share,
        "radius_menu_item_share"
    );
    assert_eq!(v.radius_menu, c.radius_menu, "radius_menu");
    assert_eq!(v.radius_menu_card, c.radius_menu_card, "radius_menu_card");
    assert_eq!(v.radius_dialog, c.radius_dialog, "radius_dialog");
    assert_eq!(v.radius_chip, c.radius_chip, "radius_chip");
    assert_eq!(v.radius_tag, c.radius_tag, "radius_tag");
    assert_eq!(v.radius_badge, c.radius_badge, "radius_badge");
    assert_eq!(
        v.radius_count_badge, c.radius_count_badge,
        "radius_count_badge"
    );
    assert_eq!(v.radius_reaction, c.radius_reaction, "radius_reaction");
    assert_eq!(
        v.radius_slider_track, c.radius_slider_track,
        "radius_slider_track"
    );
    assert_eq!(v.radius_file_icon, c.radius_file_icon, "radius_file_icon");
    assert_eq!(
        v.text_dialog_title, c.text_dialog_title,
        "text_dialog_title"
    );
    assert_eq!(v.text_panel_title, c.text_panel_title, "text_panel_title");
    assert_eq!(
        v.text_heading_section, c.text_heading_section,
        "text_heading_section"
    );
    assert_eq!(v.text_heading, c.text_heading, "text_heading");
    assert_eq!(
        v.text_heading_caption, c.text_heading_caption,
        "text_heading_caption"
    );
    assert_eq!(
        v.text_heading_group, c.text_heading_group,
        "text_heading_group"
    );
    assert_eq!(v.text_chip, c.text_chip, "text_chip");
    assert_eq!(v.text_badge, c.text_badge, "text_badge");
    assert_eq!(v.text_tag, c.text_tag, "text_tag");
    assert_eq!(v.text_count_badge, c.text_count_badge, "text_count_badge");
    assert_eq!(v.text_input, c.text_input, "text_input");
    assert_eq!(v.text_field_label, c.text_field_label, "text_field_label");
    assert_eq!(v.text_row, c.text_row, "text_row");
    assert_eq!(v.text_menu_item, c.text_menu_item, "text_menu_item");
    assert_eq!(
        v.text_menu_secondary, c.text_menu_secondary,
        "text_menu_secondary"
    );
    assert_eq!(
        v.text_menu_chevron, c.text_menu_chevron,
        "text_menu_chevron"
    );
    assert_eq!(v.text_caption, c.text_caption, "text_caption");
    assert_eq!(v.text_check_mark, c.text_check_mark, "text_check_mark");
    assert_eq!(
        v.text_check_mark_round, c.text_check_mark_round,
        "text_check_mark_round"
    );
    assert_eq!(
        v.text_section_header, c.text_section_header,
        "text_section_header"
    );
    assert_eq!(v.text_tooltip, c.text_tooltip, "text_tooltip");
    assert_eq!(
        v.text_dialog_error, c.text_dialog_error,
        "text_dialog_error"
    );
    assert_eq!(
        v.text_reaction_emoji, c.text_reaction_emoji,
        "text_reaction_emoji"
    );
    assert_eq!(
        v.text_reaction_count, c.text_reaction_count,
        "text_reaction_count"
    );
    assert_eq!(v.weight_body, c.weight_body, "weight_body");
    assert_eq!(v.weight_label, c.weight_label, "weight_label");
    assert_eq!(v.weight_strong, c.weight_strong, "weight_strong");
    assert_eq!(v.pad_dialog, c.pad_dialog, "pad_dialog");
    assert_eq!(v.gap_dialog, c.gap_dialog, "gap_dialog");
    assert_eq!(v.pad_panel_title, c.pad_panel_title, "pad_panel_title");
    assert_eq!(v.pad_panel_close, c.pad_panel_close, "pad_panel_close");
    assert_eq!(v.gap_field_label, c.gap_field_label, "gap_field_label");
    assert_eq!(v.pad_row_x, c.pad_row_x, "pad_row_x");
    assert_eq!(v.gap_row, c.gap_row, "gap_row");
    assert_eq!(v.gap_choice_row, c.gap_choice_row, "gap_choice_row");
    assert_eq!(v.pad_input_x, c.pad_input_x, "pad_input_x");
    assert_eq!(v.gap_input_icon, c.gap_input_icon, "gap_input_icon");
    assert_eq!(
        v.pad_section_header_x, c.pad_section_header_x,
        "pad_section_header_x"
    );
    assert_eq!(
        v.gap_section_header, c.gap_section_header,
        "gap_section_header"
    );
    assert_eq!(v.pad_reaction_x, c.pad_reaction_x, "pad_reaction_x");
    assert_eq!(v.gap_reaction, c.gap_reaction, "gap_reaction");
    assert_eq!(v.pad_menu_item, c.pad_menu_item, "pad_menu_item");
    assert_eq!(
        v.pad_menu_item_icon, c.pad_menu_item_icon,
        "pad_menu_item_icon"
    );
    assert_eq!(
        v.pad_menu_item_share, c.pad_menu_item_share,
        "pad_menu_item_share"
    );
    assert_eq!(
        v.pad_menu_item_indent, c.pad_menu_item_indent,
        "pad_menu_item_indent"
    );
    assert_eq!(v.gap_menu_item, c.gap_menu_item, "gap_menu_item");
    assert_eq!(
        v.gap_menu_item_header, c.gap_menu_item_header,
        "gap_menu_item_header"
    );
    assert_eq!(v.pad_menu_column, c.pad_menu_column, "pad_menu_column");
    assert_eq!(
        v.gap_slider_caption, c.gap_slider_caption,
        "gap_slider_caption"
    );
    assert_eq!(
        v.gap_colour_picker, c.gap_colour_picker,
        "gap_colour_picker"
    );
    assert_eq!(v.elev_dialog_blur, c.elev_dialog_blur, "elev_dialog_blur");
    assert_eq!(
        v.elev_menu_card_blur, c.elev_menu_card_blur,
        "elev_menu_card_blur"
    );
    assert_eq!(v.elev_menu_blur, c.elev_menu_blur, "elev_menu_blur");
    assert_eq!(
        v.elev_menu_column_blur, c.elev_menu_column_blur,
        "elev_menu_column_blur"
    );
}

#[test]
fn shell_spec_defaults_to_classic() {
    let app = new_window();
    let v = app.global::<Shell>().get_spec();
    let c = appearance::ShellSpec::classic();
    assert!(matches!(
        (v.rail_edge, c.rail_edge),
        (Edge::Start, appearance::Edge::Start)
    ));
    assert_eq!(v.rail_width_full, c.rail_width_full);
    assert_eq!(v.rail_width_icons, c.rail_width_icons);
    assert_eq!(v.top_bar_height, c.top_bar_height);
}
