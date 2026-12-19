//! The pop-out chat window draws its messages as the main window does (PR L5): the message style
//! of the look, a trial too, and the photo, time stamp and reaction switches. Settings is
//! installed with a temporary home, as in `settings.rs`.

use super::settings::{Home, store, window};
use super::*;
use crate::{ChatWindow, SettingsStore};

fn tick() {
    for _ in 0..4 {
        testing::mock_elapsed_time(std::time::Duration::from_millis(50));
    }
}

/// Opens the pop-out the way the chat's pop-out button does, with two messages in it.
fn open_popout(app: &AppWindow) -> ChatWindow {
    UiHandle::new(app.as_weak()).popout_open("48:notes".into(), "Notes".into());
    let cw = crate::ui::popout::popout_window().expect("the pop-out window");
    cw.window().set_size(LogicalSize::new(560., 680.));
    cw.set_messages(ModelRc::new(VecModel::from(vec![
        msg("m1", "from someone", false),
        msg("m2", "from me", true),
    ])));
    tick();
    cw
}

/// The photo and name buttons of the pop-out's rows.
fn profile_buttons(cw: &ChatWindow) -> usize {
    ElementHandle::find_by_accessible_label(cw, "Open profile of Me").count()
}

#[test]
fn a_pop_out_opened_with_flat_draws_flat_rows() {
    let home = Home::new("popout-flat");
    let dir = home.config_dir();
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("appearance.json"), r#"{"message_style":"flat"}"#).unwrap();
    let ui = window(home);
    let cw = open_popout(&ui.app);
    assert_eq!(cw.global::<SettingsStore>().get_message_style(), "flat");
    // A photo and a name on both rows, mine too: bubbles would give only the other person's.
    assert_eq!(profile_buttons(&cw), 4);
}

#[test]
fn an_open_pop_out_follows_the_message_style_and_the_switches() {
    let ui = window(Home::new("popout-follows"));
    let app = &ui.app;
    let cw = open_popout(app);
    let p = cw.global::<SettingsStore>();
    assert_eq!(p.get_message_style(), "bubbles");
    let bubbles = profile_buttons(&cw);

    // A message style being tried reaches the pop-out, and Revert takes it back.
    store(app).invoke_command("look-set".into(), "ms=dense".into());
    tick();
    assert_eq!(p.get_message_style(), "compact");
    assert_eq!(
        profile_buttons(&cw),
        bubbles + 2,
        "my row gets a photo and a name"
    );
    store(app).invoke_command("look-revert".into(), "".into());
    tick();
    assert_eq!(p.get_message_style(), "bubbles");

    assert!(p.get_show_avatars() && p.get_show_timestamps() && p.get_show_reactions());
    store(app).invoke_command("show-avatars".into(), "0".into());
    assert!(
        !p.get_show_avatars(),
        "the photo switch reaches the pop-out"
    );
    store(app).invoke_command("show-timestamps".into(), "0".into());
    assert!(!p.get_show_timestamps(), "the time stamp switch too");
    store(app).invoke_command("show-reactions".into(), "0".into());
    assert!(!p.get_show_reactions(), "and the reaction switch");
}
