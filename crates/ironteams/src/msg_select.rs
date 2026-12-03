//! Selecting across messages (`MsgSelect`, `ui/stores/msg_select_store.slint`): a press in a
//! message and a drag past it selects whole messages, as Teams on the web does, and Ctrl+C copies
//! them as text.
//!
//! The words of a message are selectable text, which grabs the pointer on a press, so no Slint
//! element sees where a drag goes. [`Pointer`] gets the window's own pointer events (the winit
//! hooks in `main.rs` and `ui/popout.rs`; the UI tests call it the same way) and fills the
//! store's pointer properties; the rows find the anchor and the focus from them. [`wire`] and
//! [`wire_popout`] answer the store's `copy` with the selected messages' text ([`copy_text`]),
//! which goes to the clipboard as the message menu's "Copy text" does (`MediaStore`
//! "text-copy").

use std::cell::Cell;

use slint::{ComponentHandle, LogicalPosition, Model, ModelRc};

use crate::{AppWindow, CallChatStore, ChatWindow, MediaStore, Msg, MsgSelect, SplitStore};

/// How far (logical pixels) the pointer moves from the press before the press is a drag: a
/// click with a shaky hand on the edge between two messages selects nothing.
const DRAG_SLOP: f32 = 4.0;

/// The left button of one window: where it went down while it is down.
#[derive(Default)]
pub(crate) struct Pointer {
    press: Cell<Option<LogicalPosition>>,
}

impl Pointer {
    /// The left button went down at `at` (window coordinates), before the window handles the
    /// press: any selection across messages goes (a click anywhere clears it), and the row under
    /// the pointer becomes the anchor of the next one. `in_menu`: the press is on the open message
    /// menu, whose "Copy text" copies the selection, so it stays.
    pub(crate) fn pressed(&self, sel: &MsgSelect, at: LogicalPosition, in_menu: bool) {
        if !in_menu {
            sel.invoke_clear();
        }
        sel.set_px(at.x);
        sel.set_py(at.y);
        sel.set_dragging(false);
        sel.set_pressed(true);
        self.press.set(Some(at));
    }

    /// The pointer moved to `at`. Only a move with the button down matters.
    pub(crate) fn moved(&self, sel: &MsgSelect, at: LogicalPosition) {
        let Some(press) = self.press.get() else {
            return;
        };
        sel.set_px(at.x);
        sel.set_py(at.y);
        if !sel.get_dragging() && (at.x - press.x).hypot(at.y - press.y) > DRAG_SLOP {
            sel.set_dragging(true);
        }
    }

    /// The left button went up. True when the press was a drag (a text selection, in one message
    /// or across several), which the window must not treat as a click.
    pub(crate) fn released(&self, sel: &MsgSelect) -> bool {
        let dragged = self.press.take().is_some() && sel.get_dragging();
        sel.set_pressed(false);
        sel.set_dragging(false);
        dragged
    }
}

/// One message as the copy writes it.
#[derive(Debug, Default, Clone, PartialEq)]
pub(crate) struct CopyRow {
    pub sender: String,
    pub time: String,
    pub subject: String,
    /// The message's text as "Copy text" copies it (`Msg.plain`).
    pub text: String,
    /// A line in the history (someone joined, a call ended): its text only, no header.
    pub system: bool,
    pub deleted: bool,
    /// The pictures in it, each written as "[image]".
    pub images: usize,
    /// The names of its files, one line each.
    pub files: Vec<String>,
    pub voices: usize,
    pub videos: usize,
}

/// The text of the selected messages, in reading order: each message is a header line
/// ("Name, time", as Teams on the web copies) and its lines, and a blank line separates the
/// messages. A line in the history is its text alone; a deleted message is left out. The text
/// keeps its own characters and order, so right-to-left text stays as it was written.
pub(crate) fn copy_text(rows: &[CopyRow]) -> String {
    rows.iter()
        .filter_map(block)
        .collect::<Vec<_>>()
        .join("\n\n")
}

fn block(r: &CopyRow) -> Option<String> {
    if r.deleted {
        return None;
    }
    if r.system {
        let text = r.text.trim();
        return (!text.is_empty()).then(|| text.to_string());
    }
    let mut lines: Vec<String> = Vec::new();
    let header = [r.sender.trim(), r.time.trim()]
        .into_iter()
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join(", ");
    if !header.is_empty() {
        lines.push(header);
    }
    let mut body = Vec::new();
    for line in [r.subject.trim(), r.text.trim()] {
        if !line.is_empty() {
            body.push(line.to_string());
        }
    }
    body.extend(std::iter::repeat_n("[image]".to_string(), r.images));
    body.extend(
        r.files
            .iter()
            .map(|f| f.trim())
            .filter(|f| !f.is_empty())
            .map(str::to_string),
    );
    body.extend(std::iter::repeat_n("[voice message]".to_string(), r.voices));
    body.extend(std::iter::repeat_n("[video]".to_string(), r.videos));
    if body.is_empty() {
        return None;
    }
    lines.extend(body);
    Some(lines.join("\n"))
}

/// What the copy takes from a row of the list.
pub(crate) fn copy_row(m: &Msg) -> CopyRow {
    // A grid shows at most a few pictures, the last one with "+K" for the rest.
    let pictures = |grid: &ModelRc<crate::ImageItem>| -> usize {
        grid.iter()
            .map(|im| 1 + usize::try_from(im.overflow).unwrap_or(0))
            .sum()
    };
    let placed: usize = m
        .parts
        .iter()
        .filter(|p| p.is_images)
        .map(|p| pictures(&p.images))
        .sum();
    let text = if m.plain.trim().is_empty() {
        m.headline.to_string()
    } else {
        m.plain.to_string()
    };
    CopyRow {
        sender: m.sender.to_string(),
        time: m.time.to_string(),
        subject: m.subject.to_string(),
        text,
        system: m.system,
        deleted: m.deleted,
        images: pictures(&m.images) + placed,
        files: m.files.iter().map(|f| f.name.to_string()).collect(),
        voices: m.voices.row_count(),
        videos: m.videos.row_count(),
    }
}

/// The text of the selection in `rows` (the list the selection is in), or None when there is no
/// selection across messages or nothing in it to copy.
pub(crate) fn selection_text(sel: &MsgSelect, rows: &ModelRc<Msg>) -> Option<String> {
    if !sel.get_active() {
        return None;
    }
    let (a, f) = (sel.get_anchor(), sel.get_focus());
    let from = usize::try_from(a.min(f)).ok()?;
    let to = usize::try_from(a.max(f)).ok()?;
    let picked: Vec<CopyRow> = (from..=to)
        .filter_map(|i| rows.row_data(i))
        .map(|m| copy_row(&m))
        .collect();
    let text = copy_text(&picked);
    (!text.is_empty()).then_some(text)
}

/// The main window's copy: the chat (or thread) list is "main", the split pane "column", the call
/// window's chat panel "call".
pub(crate) fn wire(app: &AppWindow) {
    let weak = app.as_weak();
    app.global::<MsgSelect>().on_copy(move || {
        let Some(app) = weak.upgrade() else {
            return;
        };
        let sel = app.global::<MsgSelect>();
        let rows = match sel.get_list().as_str() {
            "main" => app.get_messages(),
            "column" => app.global::<SplitStore>().get_messages(),
            "call" => app.global::<CallChatStore>().get_messages(),
            _ => return,
        };
        if let Some(text) = selection_text(&sel, &rows) {
            app.global::<MediaStore>()
                .invoke_command("text-copy".into(), text.into());
        }
    });
}

/// A pop-out's copy: its one list is "column". Its `MediaStore` runs the main window's.
pub(crate) fn wire_popout(cw: &ChatWindow) {
    let weak = cw.as_weak();
    cw.global::<MsgSelect>().on_copy(move || {
        let Some(cw) = weak.upgrade() else {
            return;
        };
        let sel = cw.global::<MsgSelect>();
        if sel.get_list() != "column" {
            return;
        }
        if let Some(text) = selection_text(&sel, &cw.get_messages()) {
            cw.global::<MediaStore>()
                .invoke_command("text-copy".into(), text.into());
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn said(sender: &str, time: &str, text: &str) -> CopyRow {
        CopyRow {
            sender: sender.into(),
            time: time.into(),
            text: text.into(),
            ..Default::default()
        }
    }

    #[test]
    fn each_message_is_a_header_and_its_text_with_a_blank_line_between() {
        let rows = [
            said("Sara Ali", "10:01", "Are we still on?"),
            said("Mohamed", "10:02", "Yes\nat noon"),
        ];
        assert_eq!(
            copy_text(&rows),
            "Sara Ali, 10:01\nAre we still on?\n\nMohamed, 10:02\nYes\nat noon"
        );
    }

    #[test]
    fn the_order_is_the_order_given() {
        let rows = [said("B", "9:00", "second"), said("A", "8:00", "first")];
        assert_eq!(copy_text(&rows), "B, 9:00\nsecond\n\nA, 8:00\nfirst");
    }

    #[test]
    fn right_to_left_text_keeps_its_characters_and_order() {
        let rows = [
            said("أحمد", "١٠:٠٠", "مرحبا يا عالم"),
            said("Sara", "10:01", "hello عالم 42"),
        ];
        assert_eq!(
            copy_text(&rows),
            "أحمد, ١٠:٠٠\nمرحبا يا عالم\n\nSara, 10:01\nhello عالم 42"
        );
    }

    #[test]
    fn list_lines_keep_their_bullets_and_numbers() {
        let rows = [said(
            "Sara",
            "10:00",
            "Plan:\n• one\n• two\n1. first\n2. second",
        )];
        assert_eq!(
            copy_text(&rows),
            "Sara, 10:00\nPlan:\n• one\n• two\n1. first\n2. second"
        );
    }

    #[test]
    fn a_history_line_is_its_text_alone_and_a_deleted_message_is_left_out() {
        let rows = [
            said("Sara", "10:00", "before"),
            CopyRow {
                text: "Mohamed added Sara to the chat.".into(),
                system: true,
                ..Default::default()
            },
            CopyRow {
                deleted: true,
                ..said("Sara", "10:01", "gone")
            },
            said("Sara", "10:02", "after"),
        ];
        assert_eq!(
            copy_text(&rows),
            "Sara, 10:00\nbefore\n\nMohamed added Sara to the chat.\n\nSara, 10:02\nafter"
        );
    }

    #[test]
    fn pictures_files_voice_and_video_have_a_line_each() {
        let rows = [CopyRow {
            images: 2,
            files: vec!["plan.pdf".into(), " ".into()],
            voices: 1,
            videos: 1,
            ..said("Sara", "10:00", "look")
        }];
        assert_eq!(
            copy_text(&rows),
            "Sara, 10:00\nlook\n[image]\n[image]\nplan.pdf\n[voice message]\n[video]"
        );
    }

    #[test]
    fn a_message_with_nothing_to_copy_is_left_out() {
        let rows = [said("Sara", "10:00", "  "), said("Sara", "10:01", "kept")];
        assert_eq!(copy_text(&rows), "Sara, 10:01\nkept");
        assert_eq!(copy_text(&[]), "");
    }

    #[test]
    fn a_missing_name_or_time_leaves_the_rest_of_the_header() {
        let rows = [said("", "10:00", "a"), said("Sara", "", "b")];
        assert_eq!(copy_text(&rows), "10:00\na\n\nSara\nb");
    }

    #[test]
    fn a_subject_comes_before_the_text() {
        let rows = [CopyRow {
            subject: "Release".into(),
            ..said("Sara", "10:00", "Shipped today")
        }];
        assert_eq!(copy_text(&rows), "Sara, 10:00\nRelease\nShipped today");
    }

    #[test]
    fn a_row_counts_the_pictures_of_its_grid_and_between_its_lines() {
        use crate::{BodyPart, FileItem, ImageItem};
        let grid = |n: usize, overflow: i32| {
            let mut v = vec![ImageItem::default(); n];
            if let Some(last) = v.last_mut() {
                last.overflow = overflow;
            }
            ModelRc::new(slint::VecModel::from(v))
        };
        let m = Msg {
            sender: "Sara".into(),
            time: "10:00".into(),
            plain: "look".into(),
            images: grid(4, 3),
            parts: ModelRc::new(slint::VecModel::from(vec![
                BodyPart::default(),
                BodyPart {
                    is_images: true,
                    images: grid(1, 0),
                    ..Default::default()
                },
            ])),
            files: ModelRc::new(slint::VecModel::from(vec![FileItem {
                name: "a.txt".into(),
                ..Default::default()
            }])),
            ..Default::default()
        };
        let r = copy_row(&m);
        assert_eq!(r.images, 8, "4 drawn + 3 more, and one between the lines");
        assert_eq!(r.files, ["a.txt"]);
        assert_eq!(r.text, "look");
    }

    #[test]
    fn a_card_without_text_copies_its_headline() {
        let m = Msg {
            headline: "All hands at 3".into(),
            ..Default::default()
        };
        assert_eq!(copy_row(&m).text, "All hands at 3");
    }
}
