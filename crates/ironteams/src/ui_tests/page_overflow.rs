//! Rows and strips that must not run past the page they are on: the cards of OneDrive's "For you"
//! and Workflows' "Create a workflow" show whole cards only, a long file name is cut with "…" and
//! keeps a gap before the next column, and a channel's name stays whole in the header. At every
//! window width the app allows.

use super::responsive::{on_screen, resize};
use super::*;
use crate::{AiAccessStore, DriveCard, DriveRow, DriveStore, FlowTemplateRow, FlowsStore};

const WIDTHS: [f32; 5] = [700., 900., 1100., 1400., 1920.];

fn settle() {
    for _ in 0..3 {
        testing::mock_elapsed_time(std::time::Duration::from_millis(16));
    }
}

/// How many of the cards named `card_type` are fully inside the rail's lane. Panics when one is
/// cut by the lane's edge, or when the lane itself leaves the window.
fn whole_cards(app: &AppWindow, card_type: &str, width: f32, what: &str) -> usize {
    let lane = ElementHandle::find_by_element_id(app, "CardRail::lane")
        .next()
        .expect("the card rail");
    let (lx, lw) = (lane.absolute_position().x, lane.size().width);
    assert!(
        lx + lw <= width + 0.5,
        "{what}, {width}px: the cards run past the window"
    );
    let mut shown = 0;
    for c in ElementHandle::find_by_element_type_name(app, card_type) {
        let (x, w) = (c.absolute_position().x, c.size().width);
        let inside = x >= lx - 0.5 && x + w <= lx + lw + 0.5;
        let outside = x >= lx + lw - 0.5 || x + w <= lx + 0.5;
        assert!(
            inside || outside,
            "{what}, {width}px: the card {:?} at x {x} width {w} is cut by the lane {lx} to {}",
            c.accessible_label(),
            lx + lw
        );
        if inside {
            shown += 1;
        }
    }
    shown
}

/// The cards of a rail with too many for any window: only whole ones show, the arrows move the row
/// by what fits, and the first and last cards are reachable.
fn assert_rail(app: &AppWindow, card_type: &str, total: usize, width: f32, what: &str) {
    settle();
    let first = whole_cards(app, card_type, width, what);
    assert!(
        first >= 1 && first < total,
        "{what}, {width}px: {first} of {total} show"
    );
    let next = ElementHandle::find_by_accessible_label(app, "Next cards")
        .next()
        .unwrap_or_else(|| panic!("{what}, {width}px: no next arrow"));
    assert!(
        on_screen(&next, width),
        "{what}, {width}px: the next arrow is cut"
    );
    let mut seen_last = false;
    for _ in 0..total {
        let Some(next) = ElementHandle::find_by_accessible_label(app, "Next cards").next() else {
            break;
        };
        click(&next);
        testing::mock_elapsed_time(std::time::Duration::from_millis(400));
        settle();
        assert!(whole_cards(app, card_type, width, what) >= 1);
        seen_last = ElementHandle::find_by_element_type_name(app, card_type)
            .last()
            .is_some_and(|c| {
                let lane = ElementHandle::find_by_element_id(app, "CardRail::lane")
                    .next()
                    .unwrap();
                c.absolute_position().x + c.size().width
                    <= lane.absolute_position().x + lane.size().width + 0.5
            });
        if seen_last {
            break;
        }
    }
    assert!(
        seen_last,
        "{what}, {width}px: the arrows never reach the last card"
    );
}

#[test]
fn the_for_you_cards_show_whole_cards_with_arrows() {
    for width in WIDTHS {
        let h = Harness::new();
        resize(&h.app, width);
        let cards: Vec<_> = (0..14)
            .map(|i| DriveCard {
                id: format!("c{i}").into(),
                title: format!("Quarterly planning workbook {i}").into(),
                reason: "You edited this yesterday".into(),
                kind: "excel".into(),
                thumb: Default::default(),
                has_thumb: false,
            })
            .collect();
        let d = h.app.global::<DriveStore>();
        d.set_section("home".into());
        d.set_cards(ModelRc::new(VecModel::from(cards)));
        h.app.set_view("onedrive".into());
        assert_rail(&h.app, "ForYouCard", 14, width, "For you");
    }
}

#[test]
fn the_workflow_templates_show_whole_cards_with_arrows() {
    for width in WIDTHS {
        let h = Harness::new();
        resize(&h.app, width);
        let f = h.app.global::<FlowsStore>();
        f.set_templates(ModelRc::new(VecModel::from(
            (0..12)
                .map(|i| FlowTemplateRow {
                    id: format!("t{i}").into(),
                    title: format!("Build a workflow number {i}").into(),
                    description: "Post something to a channel".into(),
                    native: i % 2 == 0,
                })
                .collect::<Vec<_>>(),
        )));
        f.set_templates_state("".into());
        f.set_can_scratch(true);
        f.set_loading(false);
        h.app.set_view("workflows".into());
        assert_rail(&h.app, "TemplateCard", 13, width, "Create a workflow");
    }
}

#[test]
fn a_long_file_name_is_cut_and_keeps_a_gap_before_the_next_column() {
    const NAME: &str =
        "rollback-plan-and-on-call-handover-final-v7-reviewed-by-legal-and-finance-teams.docx";
    // From the width where the list's fixed columns (Modified, Modified by, Size) fit beside the name.
    for width in [900., 1100., 1400., 1920.] {
        let h = Harness::new();
        resize(&h.app, width);
        let d = h.app.global::<DriveStore>();
        d.set_section("files".into());
        d.set_rows(ModelRc::new(VecModel::from(vec![DriveRow {
            id: "d1".into(),
            name: NAME.into(),
            kind: "word".into(),
            modified: "March 12, 2026 09:41".into(),
            modified_by: "Alexandria Konstantinopoulou".into(),
            size: "1.2 MB".into(),
            index: 0,
            ..Default::default()
        }])));
        h.app.set_view("onedrive".into());
        settle();
        let texts = |label: &str| -> Vec<ElementHandle> {
            ElementHandle::find_by_element_type_name(&h.app, "Text")
                .filter(|t| t.accessible_label().as_deref() == Some(label))
                .collect()
        };
        let name = texts(NAME).into_iter().next().expect("the file name");
        let modified = texts("March 12, 2026 09:41")
            .into_iter()
            .next()
            .expect("the Modified column");
        let name_end = name.absolute_position().x + name.size().width;
        assert!(
            name_end + 8. <= modified.absolute_position().x,
            "{width}px: the name ends at {name_end}, the Modified column starts at {}",
            modified.absolute_position().x
        );
        assert!(
            on_screen(&modified, width),
            "{width}px: the Modified column is cut"
        );
    }
}

#[test]
fn a_channel_header_keeps_the_channel_name_whole_and_the_buttons_on_screen() {
    const TEAM: &str = "Velents Technologies Inc.";
    const CHANNEL: &str = "code_review";
    let title = format!("{TEAM} › {CHANNEL}");
    for width in WIDTHS {
        let h = Harness::new();
        resize(&h.app, width);
        h.app.global::<AiAccessStore>().set_available(true);
        h.app.set_view("teams".into());
        h.runner()(Cmd::SelectChannel(
            "19:tech@thread.tacv2".into(),
            "tech only".into(),
        ));
        h.app.set_current_title(title.clone().into());
        h.app.set_current_team(TEAM.into());
        h.app.set_current_channel(CHANNEL.into());
        settle();
        let name = ElementHandle::find_by_element_type_name(&h.app, "Text")
            .find(|t| {
                t.accessible_label().as_deref() == Some(title.as_str())
                    && t.absolute_position().y < 120.
            })
            .unwrap_or_else(|| panic!("{width}px: the channel name"));
        assert!(
            on_screen(&name, width),
            "{width}px: the channel name is cut"
        );
        assert!(
            name.size().width >= 95.,
            "{width}px: the channel name is only {}px wide",
            name.size().width
        );
        for label in ["More chat options", "Find in channel"] {
            let found: Vec<_> = ElementHandle::find_by_accessible_label(&h.app, label).collect();
            assert!(
                found.is_empty() || found.iter().any(|e| on_screen(e, width)),
                "{width}px: {label} is cut"
            );
        }
        let chip = ElementHandle::find_by_element_type_name(&h.app, "AiAccessChip")
            .next()
            .expect("the AI chip");
        assert!(on_screen(&chip, width), "{width}px: the AI chip is cut");
    }
}
