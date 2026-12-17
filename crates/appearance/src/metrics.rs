//! Metrics: the sizes of the UI by role (a card's corner radius, a row title's text size, a
//! dialog's padding), as the numbers the Slint `Metrics` global is set to.
//!
//! A role names what a value is for, not how big it is. Each role holds the number used today:
//! [`Metrics::classic`] changes no pixel. Lengths are pixels (`f32`), weights are CSS-style
//! numbers (`i32`). Names are `<kind>_<role>`, with kind one of `radius`, `text`, `weight`,
//! `pad`, `gap` and `elev` (a shadow's blur; its offset is `elev_<role>_y` once something needs
//! it). There is no Slint here, the same way there is none in [`crate::Tokens`]: the field order
//! and names are those of `MetricTokens` in `ui/tokens/types.slint`.
//!
//! Roles are added by the change that first reads them; each later UI area adds its own.

/// The size of every role. See the module docs.
#[derive(Debug, Clone, PartialEq)]
pub struct Metrics {
    // Corner radii.
    /// A button's body, and an icon button's hover fill.
    pub radius_button: f32,
    /// The body of a stacked (icon over label) button.
    pub radius_button_stacked: f32,
    /// The keyboard focus ring around a button.
    pub radius_focus_ring: f32,
    /// A button's tooltip.
    pub radius_tooltip: f32,
    /// A text field and the search box.
    pub radius_input: f32,
    /// A colour swatch.
    pub radius_swatch: f32,
    /// A square check box.
    pub radius_checkbox: f32,
    /// The hover fill of a link, choice, switch or section-header row.
    pub radius_list_row: f32,
    /// The hover fill of a switch row that has an icon.
    pub radius_list_row_icon: f32,
    /// A menu item's hover fill.
    pub radius_menu_item: f32,
    /// A menu item in the share menu.
    pub radius_menu_item_share: f32,
    /// A popup menu card.
    pub radius_menu: f32,
    /// A popup menu card of the card variant.
    pub radius_menu_card: f32,
    /// A dialog and a dialog side panel.
    pub radius_dialog: f32,
    /// A filter chip.
    pub radius_chip: f32,
    /// A tag badge.
    pub radius_tag: f32,
    /// A status badge.
    pub radius_badge: f32,
    /// The unread count badge.
    pub radius_count_badge: f32,
    /// A reaction chip and the add-reaction chip.
    pub radius_reaction: f32,
    /// A slider's rail and its filled part.
    pub radius_slider_track: f32,
    /// A file-type icon.
    pub radius_file_icon: f32,
    // Text sizes, in unscaled pixels.
    /// A dialog's title.
    pub text_dialog_title: f32,
    /// A dialog side panel's title.
    pub text_panel_title: f32,
    /// A shelf title (heading, section variant).
    pub text_heading_section: f32,
    /// A section heading (heading, title variant).
    pub text_heading: f32,
    /// A group heading of a panel (heading, caption variant).
    pub text_heading_caption: f32,
    /// A group heading of a list (heading, group variant).
    pub text_heading_group: f32,
    /// A filter chip's label.
    pub text_chip: f32,
    /// A status badge's label.
    pub text_badge: f32,
    /// A tag badge's label.
    pub text_tag: f32,
    /// The unread count.
    pub text_count_badge: f32,
    /// What is typed in a text field and the search box.
    pub text_input: f32,
    /// The label over a text field.
    pub text_field_label: f32,
    /// The label of a link, choice, check or switch row.
    pub text_row: f32,
    /// A menu item's label.
    pub text_menu_item: f32,
    /// A menu item's trailing hint.
    pub text_menu_secondary: f32,
    /// A menu item's submenu chevron.
    pub text_menu_chevron: f32,
    /// Small hint text under or beside a label.
    pub text_caption: f32,
    /// The tick in a check box.
    pub text_check_mark: f32,
    /// The tick in a round check box.
    pub text_check_mark_round: f32,
    /// A collapsible section's header.
    pub text_section_header: f32,
    /// A tooltip.
    pub text_tooltip: f32,
    /// The error line of a dialog side panel.
    pub text_dialog_error: f32,
    /// The emoji of a reaction chip.
    pub text_reaction_emoji: f32,
    /// The count of a reaction chip.
    pub text_reaction_count: f32,
    // Font weights.
    /// Normal text.
    pub weight_body: i32,
    /// Labels, button text, initials.
    pub weight_label: i32,
    /// Titles, headings, counts.
    pub weight_strong: i32,
    // Padding.
    /// A dialog's padding.
    pub pad_dialog: f32,
    /// A dialog side panel's header, on the title side.
    pub pad_panel_title: f32,
    /// A dialog side panel's header, on the close button side.
    pub pad_panel_close: f32,
    /// A link or choice row, on each side.
    pub pad_row_x: f32,
    /// The search box, on each side.
    pub pad_input_x: f32,
    /// A collapsible section's header, on each side.
    pub pad_section_header_x: f32,
    /// A reaction chip, on each side.
    pub pad_reaction_x: f32,
    /// A menu item, on each side.
    pub pad_menu_item: f32,
    /// A menu item with an icon or kit variant, on each side.
    pub pad_menu_item_icon: f32,
    /// A share-menu item, on each side.
    pub pad_menu_item_share: f32,
    /// An indented message-menu item, on the start side.
    pub pad_menu_item_indent: f32,
    /// The padding of a menu column.
    pub pad_menu_column: f32,
    // Gaps between siblings.
    /// The gap between a dialog's header and its content.
    pub gap_dialog: f32,
    /// Between a text field's label and its box.
    pub gap_field_label: f32,
    /// Inside a link row.
    pub gap_row: f32,
    /// Between a choice's dot and its label.
    pub gap_choice_row: f32,
    /// Between the search box's icon and its text.
    pub gap_input_icon: f32,
    /// Inside a collapsible section's header.
    pub gap_section_header: f32,
    /// Between a reaction's emoji and its count.
    pub gap_reaction: f32,
    /// Inside a menu item.
    pub gap_menu_item: f32,
    /// Inside a menu item of the header, calendar or list variant.
    pub gap_menu_item_header: f32,
    /// Between a slider's caption and its rail.
    pub gap_slider_caption: f32,
    /// Between a colour swatch and its sliders.
    pub gap_colour_picker: f32,
    // Shadow blur.
    /// A dialog's shadow blur.
    pub elev_dialog_blur: f32,
    /// A card popup menu's shadow blur.
    pub elev_menu_card_blur: f32,
    /// A popup menu's shadow blur.
    pub elev_menu_blur: f32,
    /// A menu column's shadow blur.
    pub elev_menu_column_blur: f32,
}

impl Metrics {
    /// Today's numbers.
    pub fn classic() -> Metrics {
        Metrics {
            radius_button: 4.0,
            radius_button_stacked: 6.0,
            radius_focus_ring: 6.0,
            radius_tooltip: 4.0,
            radius_input: 4.0,
            radius_swatch: 4.0,
            radius_checkbox: 3.0,
            radius_list_row: 4.0,
            radius_list_row_icon: 6.0,
            radius_menu_item: 4.0,
            radius_menu_item_share: 3.0,
            radius_menu: 6.0,
            radius_menu_card: 8.0,
            radius_dialog: 8.0,
            radius_chip: 13.0,
            radius_tag: 9.0,
            radius_badge: 10.0,
            radius_count_badge: 8.0,
            radius_reaction: 12.0,
            radius_slider_track: 2.0,
            radius_file_icon: 3.0,
            text_dialog_title: 17.0,
            text_panel_title: 16.0,
            text_heading_section: 16.0,
            text_heading: 14.0,
            text_heading_caption: 12.0,
            text_heading_group: 11.0,
            text_chip: 12.0,
            text_badge: 11.0,
            text_tag: 10.0,
            text_count_badge: 10.0,
            text_input: 13.0,
            text_field_label: 12.0,
            text_row: 13.0,
            text_menu_item: 13.0,
            text_menu_secondary: 12.0,
            text_menu_chevron: 15.0,
            text_caption: 11.0,
            text_check_mark: 12.0,
            text_check_mark_round: 11.0,
            text_section_header: 12.0,
            text_tooltip: 12.0,
            text_dialog_error: 12.0,
            text_reaction_emoji: 13.0,
            text_reaction_count: 12.0,
            weight_body: 400,
            weight_label: 600,
            weight_strong: 700,
            pad_dialog: 16.0,
            gap_dialog: 10.0,
            pad_panel_title: 18.0,
            pad_panel_close: 10.0,
            gap_field_label: 4.0,
            pad_row_x: 8.0,
            gap_row: 8.0,
            gap_choice_row: 10.0,
            pad_input_x: 10.0,
            gap_input_icon: 8.0,
            pad_section_header_x: 10.0,
            gap_section_header: 6.0,
            pad_reaction_x: 8.0,
            gap_reaction: 4.0,
            pad_menu_item: 10.0,
            pad_menu_item_icon: 12.0,
            pad_menu_item_share: 8.0,
            pad_menu_item_indent: 34.0,
            gap_menu_item: 10.0,
            gap_menu_item_header: 8.0,
            pad_menu_column: 6.0,
            gap_slider_caption: 2.0,
            gap_colour_picker: 12.0,
            elev_dialog_blur: 16.0,
            elev_menu_card_blur: 16.0,
            elev_menu_blur: 8.0,
            elev_menu_column_blur: 12.0,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A value cannot change by accident: this table is the one the UI looked like before the
    /// roles existed.
    #[test]
    fn classic_is_todays_numbers() {
        let m = Metrics::classic();
        assert_eq!(m.radius_button, 4.0, "radius_button");
        assert_eq!(m.radius_button_stacked, 6.0, "radius_button_stacked");
        assert_eq!(m.radius_focus_ring, 6.0, "radius_focus_ring");
        assert_eq!(m.radius_tooltip, 4.0, "radius_tooltip");
        assert_eq!(m.radius_input, 4.0, "radius_input");
        assert_eq!(m.radius_swatch, 4.0, "radius_swatch");
        assert_eq!(m.radius_checkbox, 3.0, "radius_checkbox");
        assert_eq!(m.radius_list_row, 4.0, "radius_list_row");
        assert_eq!(m.radius_list_row_icon, 6.0, "radius_list_row_icon");
        assert_eq!(m.radius_menu_item, 4.0, "radius_menu_item");
        assert_eq!(m.radius_menu_item_share, 3.0, "radius_menu_item_share");
        assert_eq!(m.radius_menu, 6.0, "radius_menu");
        assert_eq!(m.radius_menu_card, 8.0, "radius_menu_card");
        assert_eq!(m.radius_dialog, 8.0, "radius_dialog");
        assert_eq!(m.radius_chip, 13.0, "radius_chip");
        assert_eq!(m.radius_tag, 9.0, "radius_tag");
        assert_eq!(m.radius_badge, 10.0, "radius_badge");
        assert_eq!(m.radius_count_badge, 8.0, "radius_count_badge");
        assert_eq!(m.radius_reaction, 12.0, "radius_reaction");
        assert_eq!(m.radius_slider_track, 2.0, "radius_slider_track");
        assert_eq!(m.radius_file_icon, 3.0, "radius_file_icon");
        assert_eq!(m.text_dialog_title, 17.0, "text_dialog_title");
        assert_eq!(m.text_panel_title, 16.0, "text_panel_title");
        assert_eq!(m.text_heading_section, 16.0, "text_heading_section");
        assert_eq!(m.text_heading, 14.0, "text_heading");
        assert_eq!(m.text_heading_caption, 12.0, "text_heading_caption");
        assert_eq!(m.text_heading_group, 11.0, "text_heading_group");
        assert_eq!(m.text_chip, 12.0, "text_chip");
        assert_eq!(m.text_badge, 11.0, "text_badge");
        assert_eq!(m.text_tag, 10.0, "text_tag");
        assert_eq!(m.text_count_badge, 10.0, "text_count_badge");
        assert_eq!(m.text_input, 13.0, "text_input");
        assert_eq!(m.text_field_label, 12.0, "text_field_label");
        assert_eq!(m.text_row, 13.0, "text_row");
        assert_eq!(m.text_menu_item, 13.0, "text_menu_item");
        assert_eq!(m.text_menu_secondary, 12.0, "text_menu_secondary");
        assert_eq!(m.text_menu_chevron, 15.0, "text_menu_chevron");
        assert_eq!(m.text_caption, 11.0, "text_caption");
        assert_eq!(m.text_check_mark, 12.0, "text_check_mark");
        assert_eq!(m.text_check_mark_round, 11.0, "text_check_mark_round");
        assert_eq!(m.text_section_header, 12.0, "text_section_header");
        assert_eq!(m.text_tooltip, 12.0, "text_tooltip");
        assert_eq!(m.text_dialog_error, 12.0, "text_dialog_error");
        assert_eq!(m.text_reaction_emoji, 13.0, "text_reaction_emoji");
        assert_eq!(m.text_reaction_count, 12.0, "text_reaction_count");
        assert_eq!(m.weight_body, 400, "weight_body");
        assert_eq!(m.weight_label, 600, "weight_label");
        assert_eq!(m.weight_strong, 700, "weight_strong");
        assert_eq!(m.pad_dialog, 16.0, "pad_dialog");
        assert_eq!(m.gap_dialog, 10.0, "gap_dialog");
        assert_eq!(m.pad_panel_title, 18.0, "pad_panel_title");
        assert_eq!(m.pad_panel_close, 10.0, "pad_panel_close");
        assert_eq!(m.gap_field_label, 4.0, "gap_field_label");
        assert_eq!(m.pad_row_x, 8.0, "pad_row_x");
        assert_eq!(m.gap_row, 8.0, "gap_row");
        assert_eq!(m.gap_choice_row, 10.0, "gap_choice_row");
        assert_eq!(m.pad_input_x, 10.0, "pad_input_x");
        assert_eq!(m.gap_input_icon, 8.0, "gap_input_icon");
        assert_eq!(m.pad_section_header_x, 10.0, "pad_section_header_x");
        assert_eq!(m.gap_section_header, 6.0, "gap_section_header");
        assert_eq!(m.pad_reaction_x, 8.0, "pad_reaction_x");
        assert_eq!(m.gap_reaction, 4.0, "gap_reaction");
        assert_eq!(m.pad_menu_item, 10.0, "pad_menu_item");
        assert_eq!(m.pad_menu_item_icon, 12.0, "pad_menu_item_icon");
        assert_eq!(m.pad_menu_item_share, 8.0, "pad_menu_item_share");
        assert_eq!(m.pad_menu_item_indent, 34.0, "pad_menu_item_indent");
        assert_eq!(m.gap_menu_item, 10.0, "gap_menu_item");
        assert_eq!(m.gap_menu_item_header, 8.0, "gap_menu_item_header");
        assert_eq!(m.pad_menu_column, 6.0, "pad_menu_column");
        assert_eq!(m.gap_slider_caption, 2.0, "gap_slider_caption");
        assert_eq!(m.gap_colour_picker, 12.0, "gap_colour_picker");
        assert_eq!(m.elev_dialog_blur, 16.0, "elev_dialog_blur");
        assert_eq!(m.elev_menu_card_blur, 16.0, "elev_menu_card_blur");
        assert_eq!(m.elev_menu_blur, 8.0, "elev_menu_blur");
        assert_eq!(m.elev_menu_column_blur, 12.0, "elev_menu_column_blur");
    }
}
