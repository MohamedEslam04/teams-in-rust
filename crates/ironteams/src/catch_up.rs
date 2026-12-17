//! Catch-up: which unread chat comes next (Alt+Down / Alt+Up, and Alt+Shift+Down / Alt+Shift+Up
//! which wrap around the list), what the "Catch up" chip opens and
//! the counts behind the chip and the "While you were away" card. The rows are the chat list in
//! the order it is drawn; the effects (opening the chat, the banner) live in `ui/app.slint`.
//!
//! Also where the arrow keys go in the chat list and the teams list (Settings > General >
//! Keyboard, `ui/organisms/sidebar.slint`): the next or previous row as drawn, collapsed parts
//! left out.

use crate::ui_api::UiHandle;
use crate::{AppWindow, ChatRow, SectionRow, ShortcutApi, TeamRow};
use slint::{ComponentHandle, Model, ModelRc, VecModel};

/// What the navigation needs to know about a row of the chat list.
#[derive(Clone, Debug, PartialEq)]
pub struct Row {
    pub id: String,
    pub unread: bool,
    pub mention: bool,
}

/// Which way to move from the open chat.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    /// The chip: the first unread chat, one that mentions me first.
    First,
    Next,
    Previous,
    /// Like `Next` / `Previous`, but past the end of the list it carries on from the other end
    /// (Alt+Shift+Down / Alt+Shift+Up). The open chat itself is never the answer.
    NextWrap,
    PreviousWrap,
}

impl Step {
    fn from_int(n: i32) -> Self {
        match n {
            0 => Step::First,
            2 => Step::NextWrap,
            -2 => Step::PreviousWrap,
            n if n < 0 => Step::Previous,
            _ => Step::Next,
        }
    }
}

/// The same chat can sit in two models while the list is being redrawn: the first row wins.
fn deduped(rows: &[Row]) -> Vec<&Row> {
    let mut seen = std::collections::HashSet::new();
    rows.iter().filter(|r| seen.insert(r.id.as_str())).collect()
}

/// The chat to open for `step`, or `None` when there is nothing unread that way. `Next` and
/// `Previous` do not wrap, `NextWrap` and `PreviousWrap` do; a `current` that is not in the list counts as before the first row
/// for `Next` and after the last for `Previous`.
pub fn target(current: &str, rows: &[Row], step: Step) -> Option<String> {
    let rows = deduped(rows);
    let found = match step {
        Step::First => rows
            .iter()
            .find(|r| r.unread && r.mention)
            .or_else(|| rows.iter().find(|r| r.unread)),
        Step::Next => {
            let from = rows
                .iter()
                .position(|r| r.id == current)
                .map_or(0, |i| i + 1);
            rows[from..].iter().find(|r| r.unread)
        }
        Step::Previous => {
            let to = rows
                .iter()
                .position(|r| r.id == current)
                .unwrap_or(rows.len());
            rows[..to].iter().rev().find(|r| r.unread)
        }
        Step::NextWrap => {
            let from = rows
                .iter()
                .position(|r| r.id == current)
                .map_or(0, |i| i + 1);
            let (after, before) = rows.split_at(from);
            before
                .iter()
                .chain(after.iter())
                .find(|r| r.unread && r.id != current)
        }
        Step::PreviousWrap => {
            let to = rows
                .iter()
                .position(|r| r.id == current)
                .unwrap_or(rows.len());
            let (before, after) = rows.split_at(to);
            before
                .iter()
                .rev()
                .chain(after.iter().rev())
                .find(|r| r.unread && r.id != current)
        }
    };
    found.map(|r| r.id.clone())
}

/// The unread chats and how many of them mention me.
pub fn counts(rows: &[Row]) -> (usize, usize) {
    let rows = deduped(rows);
    let unread = rows.iter().filter(|r| r.unread);
    (unread.clone().count(), unread.filter(|r| r.mention).count())
}

/// The list in drawn order: Favorites, the sections, Chats, then Teams and channels.
fn flatten(
    favorites: &ModelRc<ChatRow>,
    sections: &ModelRc<SectionRow>,
    main: &ModelRc<ChatRow>,
    channels: &ModelRc<ChatRow>,
) -> Vec<Row> {
    let section_rows = sections
        .iter()
        .flat_map(|s| s.items.iter().collect::<Vec<_>>());
    favorites
        .iter()
        .chain(section_rows)
        .chain(main.iter())
        .chain(channels.iter())
        .map(|c| Row {
            id: c.id.to_string(),
            unread: c.unread,
            mention: c.mention,
        })
        .collect()
}

/// Which parts of the chat list are open, in the order `ShortcutApi.list-step` sends them.
const FAVORITES: usize = 0;
const CHATS: usize = 1;
const MEETINGS: usize = 2;
const MEETINGS_ALL: usize = 3;
const MUTED: usize = 4;
const MUTED_ALL: usize = 5;
const CHANNELS: usize = 6;
/// Meetings and Muted show this many rows until "See all".
const SECTION_FIRST: usize = 5;

/// The ids of the chat list's rows the arrow keys go through, in drawn order: Favorites, the
/// open sections, Chats, Meetings and Muted (their first five until "See all"; their rows end
/// `main`), then Teams and channels. A closed part is left out.
pub fn drawn(
    favorites: &[ChatRow],
    sections: &[SectionRow],
    main: &[ChatRow],
    channels: &[ChatRow],
    open: &[bool],
) -> Vec<String> {
    let on = |i: usize| open.get(i).copied().unwrap_or(false);
    let start = |section: &str| main.iter().position(|c| c.section == section);
    let (meetings, muted) = (start("meetings"), start("muted"));
    let mut ids = Vec::new();
    if on(FAVORITES) {
        ids.extend(favorites.iter().map(|c| c.id.to_string()));
    }
    for s in sections.iter().filter(|s| s.expanded) {
        ids.extend(s.items.iter().map(|c| c.id.to_string()));
    }
    for (i, c) in main.iter().enumerate() {
        let shown = match c.section.as_str() {
            "meetings" => {
                on(MEETINGS) && (on(MEETINGS_ALL) || i < meetings.unwrap_or(0) + SECTION_FIRST)
            }
            "muted" => on(MUTED) && (on(MUTED_ALL) || i < muted.unwrap_or(0) + SECTION_FIRST),
            _ => on(CHATS),
        };
        if shown {
            ids.push(c.id.to_string());
        }
    }
    if on(CHANNELS) {
        ids.extend(channels.iter().map(|c| c.id.to_string()));
    }
    ids
}

/// What has to open before the chat `id` shows in the chat list, for "Only show it in the list":
/// `[]` when it already shows; `["favorites"]`, `["chats"]`, `["meetings"]`, `["meetings-all"]`,
/// `["muted"]`, `["muted-all"]` or `["channels"]` for the part (and, with "-all", the rest of it)
/// that is closed; `["section", id]` for a collapsed section of mine; `["filter"]` when no row of
/// the list as drawn holds it (the filter hides it, or it is not listed).
pub fn reveal_place(
    id: &str,
    favorites: &[ChatRow],
    sections: &[SectionRow],
    main: &[ChatRow],
    channels: &[ChatRow],
    open: &[bool],
) -> Vec<String> {
    if drawn(favorites, sections, main, channels, open)
        .iter()
        .any(|d| d == id)
    {
        return Vec::new();
    }
    let word = |w: &str| vec![w.to_string()];
    if favorites.iter().any(|c| c.id == id) {
        return word("favorites");
    }
    if let Some(s) = sections.iter().find(|s| s.items.iter().any(|c| c.id == id)) {
        return vec!["section".to_string(), s.id.to_string()];
    }
    if let Some(i) = main.iter().position(|c| c.id == id) {
        let first = |section: &str| main.iter().position(|c| c.section == section).unwrap_or(0);
        return match main[i].section.as_str() {
            "meetings" if i >= first("meetings") + SECTION_FIRST => word("meetings-all"),
            "meetings" => word("meetings"),
            "muted" if i >= first("muted") + SECTION_FIRST => word("muted-all"),
            "muted" => word("muted"),
            _ => word("chats"),
        };
    }
    if channels.iter().any(|c| c.id == id) {
        return word("channels");
    }
    word("filter")
}

/// The channels of the teams list the arrow keys go through, in drawn order, with the title
/// opening one takes ("Team › Channel"): the channels of the open teams (a hidden team only while
/// the hidden teams are shown), their hidden channels while those are shown.
pub fn team_channels(teams: &[TeamRow]) -> Vec<(String, String)> {
    let mut out = Vec::new();
    for t in teams
        .iter()
        .filter(|t| t.expanded && (!t.hidden || t.hidden_teams_open))
    {
        let hidden: Vec<_> = if t.hidden_channels_open {
            t.hidden_channels.iter().collect()
        } else {
            Vec::new()
        };
        for ch in t.channels.iter().chain(hidden) {
            out.push((ch.id.to_string(), format!("{} › {}", t.name, ch.name)));
        }
    }
    out
}

/// Where an arrow key goes from `current` among `ids`: `1` the next row, `-1` the previous, `2`
/// the last, `-2` the first, `0` the row itself. From a row that is not listed, down starts at
/// the first and up at the last. `None` past either end, or when it would stay put.
pub fn step(current: &str, ids: &[String], step: i32) -> Option<usize> {
    let last = ids.len().checked_sub(1)?;
    let at = ids.iter().position(|id| id == current);
    let to = match step {
        0 => at?,
        -2 => 0,
        2 => last,
        s if s < 0 => match at {
            Some(i) => i.checked_sub(1)?,
            None => last,
        },
        _ => match at {
            Some(i) if i < last => i + 1,
            Some(_) => return None,
            None => 0,
        },
    };
    (step == 0 || at != Some(to)).then_some(to)
}

/// Attaches the catch-up functions to the shortcut API of a window.
pub fn attach(window: &AppWindow) {
    let api = window.global::<ShortcutApi>();
    api.on_catch_up_target(|current, step, fav, sections, main, chans| {
        let rows = flatten(&fav, &sections, &main, &chans);
        target(&current, &rows, Step::from_int(step))
            .unwrap_or_default()
            .into()
    });
    api.on_catch_up_counts(|fav, sections, main, chans| {
        let (chats, mentions) = counts(&flatten(&fav, &sections, &main, &chans));
        ModelRc::new(VecModel::from(vec![chats as i32, mentions as i32]))
    });
    api.on_list_step(|current, n, fav, sections, main, chans, open| {
        let all = |m: &ModelRc<ChatRow>| m.iter().collect::<Vec<_>>();
        let ids = drawn(
            &all(&fav),
            &sections.iter().collect::<Vec<_>>(),
            &all(&main),
            &all(&chans),
            &open.iter().collect::<Vec<_>>(),
        );
        step(&current, &ids, n)
            .map(|i| ids[i].clone())
            .unwrap_or_default()
            .into()
    });
    api.on_reveal_place(|id, fav, sections, main, chans, open| {
        let all = |m: &ModelRc<ChatRow>| m.iter().collect::<Vec<_>>();
        let place = reveal_place(
            &id,
            &all(&fav),
            &sections.iter().collect::<Vec<_>>(),
            &all(&main),
            &all(&chans),
            &open.iter().collect::<Vec<_>>(),
        );
        ModelRc::new(VecModel::from(
            place
                .into_iter()
                .map(slint::SharedString::from)
                .collect::<Vec<_>>(),
        ))
    });
    api.on_teams_step(|current, n, teams| {
        let rows = team_channels(&teams.iter().collect::<Vec<_>>());
        let ids: Vec<String> = rows.iter().map(|(id, _)| id.clone()).collect();
        let found: Vec<slint::SharedString> = step(&current, &ids, n)
            .map(|i| vec![rows[i].0.clone().into(), rows[i].1.clone().into()])
            .unwrap_or_default();
        ModelRc::new(VecModel::from(found))
    });
    // "You're all caught up": the same transient notice the backend shows.
    let ui = UiHandle::new(window.as_weak());
    api.on_notify(move |text| ui.info(text.to_string()));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn r(id: &str, unread: bool, mention: bool) -> Row {
        Row {
            id: id.into(),
            unread,
            mention,
        }
    }

    fn list() -> Vec<Row> {
        vec![
            r("a", false, false),
            r("b", true, false),
            r("c", false, false),
            r("d", true, true),
            r("e", true, false),
        ]
    }

    #[test]
    fn next_is_the_first_unread_below_the_open_chat() {
        assert_eq!(target("a", &list(), Step::Next).as_deref(), Some("b"));
        assert_eq!(target("b", &list(), Step::Next).as_deref(), Some("d"));
        assert_eq!(target("d", &list(), Step::Next).as_deref(), Some("e"));
    }

    #[test]
    fn previous_is_the_last_unread_above_the_open_chat() {
        assert_eq!(target("e", &list(), Step::Previous).as_deref(), Some("d"));
        assert_eq!(target("d", &list(), Step::Previous).as_deref(), Some("b"));
    }

    #[test]
    fn there_is_no_wrap_around() {
        assert_eq!(target("e", &list(), Step::Next), None);
        assert_eq!(target("b", &list(), Step::Previous), None);
        assert_eq!(target("a", &list(), Step::Previous), None);
    }

    #[test]
    fn next_wrap_goes_on_from_the_top_after_the_last_unread() {
        assert_eq!(target("a", &list(), Step::NextWrap).as_deref(), Some("b"));
        assert_eq!(target("d", &list(), Step::NextWrap).as_deref(), Some("e"));
        assert_eq!(target("e", &list(), Step::NextWrap).as_deref(), Some("b"));
    }

    #[test]
    fn previous_wrap_goes_on_from_the_bottom_before_the_first_unread() {
        assert_eq!(
            target("e", &list(), Step::PreviousWrap).as_deref(),
            Some("d")
        );
        assert_eq!(
            target("b", &list(), Step::PreviousWrap).as_deref(),
            Some("e")
        );
        assert_eq!(
            target("a", &list(), Step::PreviousWrap).as_deref(),
            Some("e")
        );
    }

    #[test]
    fn a_wrap_never_lands_on_the_open_chat() {
        // The open chat is the only unread one: there is nothing else to go to.
        let only = vec![r("a", false, false), r("b", true, false)];
        assert_eq!(target("b", &only, Step::NextWrap), None);
        assert_eq!(target("b", &only, Step::PreviousWrap), None);
        // Another unread chat exists: it is reached from either end.
        assert_eq!(target("a", &only, Step::NextWrap).as_deref(), Some("b"));
        assert_eq!(target("a", &only, Step::PreviousWrap).as_deref(), Some("b"));
    }

    #[test]
    fn a_wrap_with_a_chat_that_is_not_listed_starts_from_the_edge() {
        assert_eq!(target("", &list(), Step::NextWrap).as_deref(), Some("b"));
        assert_eq!(
            target("gone", &list(), Step::PreviousWrap).as_deref(),
            Some("e")
        );
    }

    #[test]
    fn a_chat_that_is_not_listed_starts_from_the_edge() {
        assert_eq!(target("", &list(), Step::Next).as_deref(), Some("b"));
        assert_eq!(
            target("gone", &list(), Step::Previous).as_deref(),
            Some("e")
        );
    }

    #[test]
    fn the_chip_prefers_a_mention_then_the_first_unread() {
        assert_eq!(target("a", &list(), Step::First).as_deref(), Some("d"));
        let plain = vec![
            r("a", false, false),
            r("b", true, false),
            r("c", true, false),
        ];
        assert_eq!(target("", &plain, Step::First).as_deref(), Some("b"));
        // A mention only counts while the chat is unread.
        assert_eq!(target("", &[r("a", false, true)], Step::First), None);
    }

    #[test]
    fn nothing_unread_means_no_target() {
        let none = vec![r("a", false, false), r("b", false, false)];
        for step in [
            Step::First,
            Step::Next,
            Step::Previous,
            Step::NextWrap,
            Step::PreviousWrap,
        ] {
            assert_eq!(target("a", &none, step), None);
        }
        assert_eq!(target("a", &[], Step::Next), None);
    }

    #[test]
    fn a_chat_listed_twice_counts_once() {
        let rows = vec![r("a", true, true), r("b", true, false), r("a", true, true)];
        assert_eq!(counts(&rows), (2, 1));
        assert_eq!(target("a", &rows, Step::Next).as_deref(), Some("b"));
    }

    fn chat(id: &str, section: &str) -> ChatRow {
        ChatRow {
            id: id.into(),
            section: section.into(),
            ..Default::default()
        }
    }

    #[test]
    fn the_arrow_keys_go_through_the_list_as_drawn() {
        let fav = [chat("f1", "favorites")];
        let sections = [SectionRow {
            expanded: true,
            items: ModelRc::new(VecModel::from(vec![chat("s1", "s")])),
            ..Default::default()
        }];
        let mut main = vec![chat("c1", "chats"), chat("c2", "chats")];
        main.extend((1..=7).map(|i| chat(&format!("m{i}"), "meetings")));
        main.push(chat("u1", "muted"));
        let chans = [chat("ch1", "channels")];
        // Everything open but the rows behind Meetings' "See all"; Muted closed.
        let open = [true, true, true, false, false, false, true];
        let ids = drawn(&fav, &sections, &main, &chans, &open);
        assert_eq!(
            ids,
            ["f1", "s1", "c1", "c2", "m1", "m2", "m3", "m4", "m5", "ch1"]
        );
        // A closed section and closed Favorites are left out.
        let closed = [SectionRow {
            expanded: false,
            ..sections[0].clone()
        }];
        let open = [false, true, false, false, false, false, false];
        assert_eq!(drawn(&fav, &closed, &main, &chans, &open), ["c1", "c2"]);
    }

    #[test]
    fn a_chat_in_a_closed_part_says_what_to_open_and_a_hidden_one_says_filter() {
        let fav = [chat("f1", "favorites")];
        let sec = |expanded| SectionRow {
            id: "s".into(),
            expanded,
            items: ModelRc::new(VecModel::from(vec![chat("s1", "s")])),
            ..Default::default()
        };
        let mut main = vec![chat("c1", "chats")];
        main.extend((1..=7).map(|i| chat(&format!("m{i}"), "meetings")));
        main.extend((1..=2).map(|i| chat(&format!("u{i}"), "muted")));
        let chans = [chat("ch1", "channels")];
        let place = |id: &str, sections: &[SectionRow], open: &[bool]| {
            reveal_place(id, &fav, sections, &main, &chans, open)
        };
        let all_open = [true, true, true, true, true, true, true];
        // Already drawn: nothing to open.
        assert!(place("c1", &[sec(true)], &all_open).is_empty());
        assert!(place("m7", &[sec(true)], &all_open).is_empty());
        // Each closed part names itself.
        let none = [false; 7];
        assert_eq!(place("f1", &[sec(true)], &none), ["favorites"]);
        assert_eq!(place("c1", &[sec(true)], &none), ["chats"]);
        assert_eq!(place("ch1", &[sec(true)], &none), ["channels"]);
        assert_eq!(place("s1", &[sec(false)], &all_open), ["section", "s"]);
        // Meetings and Muted: the first five need the part open, the rest "See all" too.
        assert_eq!(place("m2", &[], &none), ["meetings"]);
        assert_eq!(
            place("m6", &[], &[true, true, true, false, true, true, true]),
            ["meetings-all"]
        );
        assert_eq!(place("u1", &[], &none), ["muted"]);
        // Not in any list as drawn (a filter hides it): the filter has to go.
        assert_eq!(place("gone", &[sec(true)], &all_open), ["filter"]);
    }

    #[test]
    fn a_step_moves_one_row_and_home_and_end_go_to_the_ends() {
        let ids: Vec<String> = ["a", "b", "c"].map(String::from).to_vec();
        assert_eq!(step("a", &ids, 1), Some(1));
        assert_eq!(step("b", &ids, -1), Some(0));
        assert_eq!(step("c", &ids, 1), None, "past the end");
        assert_eq!(step("a", &ids, -1), None, "past the start");
        assert_eq!(step("b", &ids, 2), Some(2));
        assert_eq!(step("b", &ids, -2), Some(0));
        assert_eq!(step("a", &ids, -2), None, "already first");
        // From a chat that is not listed (none open): down starts at the top, up at the bottom.
        assert_eq!(step("", &ids, 1), Some(0));
        assert_eq!(step("gone", &ids, -1), Some(2));
        assert_eq!(step("b", &ids, 0), Some(1));
        assert_eq!(step("gone", &ids, 0), None);
        assert_eq!(step("a", &[], 1), None);
    }

    #[test]
    fn the_teams_list_goes_through_the_channels_of_open_teams() {
        use crate::ChannelRow;
        let ch = |id: &str, name: &str| ChannelRow {
            id: id.into(),
            name: name.into(),
            ..Default::default()
        };
        let team = |name: &str, expanded: bool, channels: Vec<ChannelRow>| TeamRow {
            name: name.into(),
            expanded,
            channels: ModelRc::new(VecModel::from(channels)),
            ..Default::default()
        };
        let mut eng = team("Eng", true, vec![ch("e1", "General"), ch("e2", "Build")]);
        eng.hidden_channels = ModelRc::new(VecModel::from(vec![ch("e3", "Old")]));
        let sales = team("Sales", false, vec![ch("s1", "General")]);
        let mut hidden = team("Hidden", true, vec![ch("h1", "General")]);
        hidden.hidden = true;
        let rows = team_channels(&[eng.clone(), sales, hidden.clone()]);
        assert_eq!(
            rows,
            [
                ("e1".to_string(), "Eng › General".to_string()),
                ("e2".to_string(), "Eng › Build".to_string()),
            ]
        );
        eng.hidden_channels_open = true;
        hidden.hidden_teams_open = true;
        let ids: Vec<String> = team_channels(&[eng, hidden])
            .into_iter()
            .map(|(id, _)| id)
            .collect();
        assert_eq!(ids, ["e1", "e2", "e3", "h1"]);
    }

    #[test]
    fn counts_unread_chats_and_mentions() {
        assert_eq!(counts(&list()), (3, 1));
        assert_eq!(counts(&[]), (0, 0));
    }

    #[test]
    fn the_steps_map_from_the_ui_numbers() {
        assert_eq!(Step::from_int(0), Step::First);
        assert_eq!(Step::from_int(1), Step::Next);
        assert_eq!(Step::from_int(-1), Step::Previous);
        assert_eq!(Step::from_int(2), Step::NextWrap);
        assert_eq!(Step::from_int(-2), Step::PreviousWrap);
    }
}
