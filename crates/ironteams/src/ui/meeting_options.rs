//! UI-thread side of the Meeting options dialog: fills `MeetingOptionsStore`.

use super::UiHandle;
use crate::backend::MeetingOptionsView;
use crate::{AppWindow, MeetingOptionsStore};
use slint::ComponentHandle;

impl UiHandle {
    /// Shows the dialog as `view` says (a closed view hides it).
    pub fn meeting_options(&self, view: MeetingOptionsView) {
        self.run(move |w: AppWindow| set_meeting_options(&w, view));
    }
}

fn set_meeting_options(w: &AppWindow, v: MeetingOptionsView) {
    let s = w.global::<MeetingOptionsStore>();
    s.set_loading(v.loading);
    s.set_loaded(v.loaded);
    s.set_saving(v.saving);
    s.set_editable(v.editable);
    s.set_can_save(v.can_save);
    s.set_error(v.error.into());
    s.set_bypass(v.bypass.into());
    s.set_presenters(v.presenters.into());
    s.set_chat(v.chat.into());
    s.set_attendee_mic(v.attendee_mic);
    s.set_attendee_camera(v.attendee_camera);
    s.set_reactions(v.reactions);
    s.set_record(v.record);
    s.set_open(v.open);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn window() -> AppWindow {
        thread_local! { static INIT: std::sync::Once = const { std::sync::Once::new() }; }
        INIT.with(|once| once.call_once(i_slint_backend_testing::init_no_event_loop));
        AppWindow::new().unwrap()
    }

    #[test]
    fn the_view_fills_the_store_and_a_closed_view_hides_the_dialog() {
        let w = window();
        let s = w.global::<MeetingOptionsStore>();
        set_meeting_options(
            &w,
            MeetingOptionsView {
                open: true,
                loaded: true,
                editable: true,
                can_save: true,
                bypass: "OrganizerOnly".into(),
                presenters: "Everyone".into(),
                chat: "InMeeting".into(),
                attendee_mic: true,
                reactions: true,
                ..Default::default()
            },
        );
        assert!(s.get_open() && s.get_loaded() && s.get_editable() && s.get_can_save());
        assert_eq!(s.get_bypass(), "OrganizerOnly");
        assert_eq!(s.get_chat(), "InMeeting");
        assert!(s.get_attendee_mic() && !s.get_attendee_camera() && s.get_reactions());
        set_meeting_options(&w, MeetingOptionsView::default());
        assert!(!s.get_open() && !s.get_loaded());
    }

    #[test]
    fn a_dialog_still_reading_shows_loading_and_no_choices() {
        let w = window();
        let s = w.global::<MeetingOptionsStore>();
        set_meeting_options(
            &w,
            MeetingOptionsView {
                open: true,
                loading: true,
                editable: true,
                ..Default::default()
            },
        );
        assert!(s.get_open() && s.get_loading() && !s.get_loaded());
    }
}
