//! The message box and the list of the call window's chat panel (`CallChatStore`) do what the main
//! window's do: a stored draft comes back in it, an inline picture and dictated words go in at its
//! cursor, and a selection across its messages copies from its own list. The panel's store is set
//! the way `ui/call_chat.rs` does when the chat opens.

use super::*;
use crate::{CallChatStore, ComposeStore, InlineImageStore, MediaStore, MsgSelect};

const CONV: &str = "19:meeting_NzQ1@thread.v2";
const OTHER_CONV: &str = "19:other@thread.v2";

fn panel(app: &AppWindow) {
    let s = app.global::<CallChatStore>();
    s.set_open(true);
    s.set_conv_id(CONV.into());
}

fn caret(app: &AppWindow, at: i32) {
    app.global::<InlineImageStore>().set_caret(at);
}

#[test]
fn a_stored_draft_comes_back_in_the_panels_box_of_that_chat_only() {
    let app = new_window();
    let ui = UiHandle::new(app.as_weak());
    panel(&app);
    let s = app.global::<CallChatStore>();
    ui.second_draft(CONV.into(), "see you at five".into());
    assert_eq!(s.get_draft(), "see you at five");

    ui.second_draft(OTHER_CONV.into(), "not this one".into());
    assert_eq!(s.get_draft(), "see you at five", "another chat's draft");

    s.set_open(false);
    ui.second_draft(CONV.into(), "while closed".into());
    assert_eq!(
        s.get_draft(),
        "see you at five",
        "a closed panel has no box"
    );
}

#[test]
fn an_inline_picture_goes_in_at_the_panels_cursor() {
    let app = new_window();
    let ui = UiHandle::new(app.as_weak());
    panel(&app);
    let s = app.global::<CallChatStore>();
    s.set_draft("hello world".into());
    caret(&app, 5);
    ui.insert_inline_image(3, Some(CONV.into()));
    let (expected, after) = crate::support::inline_images::insert("hello world", 5, 3);
    assert_eq!(s.get_draft(), expected.as_str());
    assert_eq!(
        app.global::<InlineImageStore>().get_caret(),
        i32::try_from(after).unwrap(),
        "the cursor goes after the picture"
    );
    assert_eq!(app.get_draft(), "", "the main box is left alone");
}

#[test]
fn dictated_words_go_in_at_the_panels_cursor() {
    let app = new_window();
    let ui = UiHandle::new(app.as_weak());
    panel(&app);
    let s = app.global::<CallChatStore>();
    s.set_draft("abcdef".into());
    caret(&app, 3);
    ui.insert_dictation("X".into(), Some(CONV.into()));
    assert_eq!(s.get_draft(), "abc X def");
    assert_eq!(app.global::<InlineImageStore>().get_caret(), 5);

    // A chat the panel does not show takes nothing.
    ui.insert_dictation("Y".into(), Some(OTHER_CONV.into()));
    assert_eq!(s.get_draft(), "abc X def");
}

#[test]
fn when_the_split_pane_shows_the_same_chat_the_box_in_use_gets_the_edit() {
    let app = new_window();
    let ui = UiHandle::new(app.as_weak());
    panel(&app);
    let split = app.global::<crate::SplitStore>();
    split.set_conv_id(CONV.into());
    split.set_draft("abcdef".into());
    let call = app.global::<CallChatStore>();
    call.set_draft("abcdef".into());
    caret(&app, 3);

    app.global::<ComposeStore>().set_in_use("split".into());
    ui.insert_dictation("X".into(), Some(CONV.into()));
    assert_eq!(split.get_draft(), "abc X def");
    assert_eq!(call.get_draft(), "abcdef");

    app.global::<ComposeStore>().set_in_use("call".into());
    caret(&app, 0);
    ui.insert_dictation("Y".into(), Some(CONV.into()));
    assert_eq!(call.get_draft(), "Y abcdef");
    assert_eq!(split.get_draft(), "abc X def");
}

#[test]
fn a_selection_across_the_panels_messages_copies_their_text_from_its_own_list() {
    let app = new_window();
    panel(&app);
    let s = app.global::<CallChatStore>();
    s.set_messages(ModelRc::new(VecModel::from(vec![
        msg("m1", "first", false),
        msg("m2", "second", true),
        msg("m3", "third", false),
    ])));
    // The split pane's list holds other messages: the copy must not read it.
    app.global::<crate::SplitStore>()
        .set_messages(ModelRc::new(VecModel::from(vec![msg(
            "s1",
            "elsewhere",
            false,
        )])));
    let copies = Log::default();
    let c = copies.clone();
    app.global::<MediaStore>().on_command(move |n, a| {
        if n == "text-copy" {
            c.borrow_mut().push(a.to_string());
        }
    });

    let sel = app.global::<MsgSelect>();
    sel.set_list("call".into());
    sel.set_anchor(0);
    sel.set_focus(1);
    sel.set_active(true);
    sel.invoke_copy();
    let copied = copies.borrow();
    assert_eq!(copied.len(), 1);
    assert!(copied[0].contains("first") && copied[0].contains("second"));
    assert!(!copied[0].contains("third") && !copied[0].contains("elsewhere"));
}
