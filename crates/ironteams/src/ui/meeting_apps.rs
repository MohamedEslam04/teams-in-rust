//! UI-thread side of the call window's Apps panel: fills `MeetingAppsStore`.

use super::UiHandle;
use crate::backend::appstore::meeting_apps::MeetingAppsView;
use crate::{AppWindow, MeetingAppRow, MeetingAppsStore};
use slint::{ComponentHandle, ModelRc, VecModel};

impl UiHandle {
    /// Shows the meeting's apps as `view` says.
    pub(crate) fn meeting_apps(&self, view: MeetingAppsView) {
        self.run(move |w: AppWindow| set_meeting_apps(&w, view));
    }
}

fn set_meeting_apps(w: &AppWindow, v: MeetingAppsView) {
    let s = w.global::<MeetingAppsStore>();
    s.set_loading(v.loading);
    s.set_note(v.note.into());
    s.set_apps(ModelRc::new(VecModel::from(
        v.apps
            .into_iter()
            .map(|a| MeetingAppRow {
                id: a.id.into(),
                name: a.name.into(),
                app: a.app.into(),
                hosted: a.hosted,
            })
            .collect::<Vec<_>>(),
    )));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::backend::appstore::meeting_apps::MeetingAppItem;
    use slint::Model;

    fn window() -> AppWindow {
        thread_local! { static INIT: std::sync::Once = const { std::sync::Once::new() }; }
        INIT.with(|once| once.call_once(i_slint_backend_testing::init_no_event_loop));
        AppWindow::new().unwrap()
    }

    #[test]
    fn the_view_fills_the_rows_and_the_note() {
        let w = window();
        set_meeting_apps(
            &w,
            MeetingAppsView {
                loading: false,
                note: String::new(),
                apps: vec![
                    MeetingAppItem {
                        id: "tab-wb".into(),
                        name: "Whiteboard".into(),
                        app: String::new(),
                        hosted: true,
                    },
                    MeetingAppItem {
                        id: "tab-polls".into(),
                        name: "Polls".into(),
                        app: "Forms".into(),
                        hosted: false,
                    },
                ],
            },
        );
        let s = w.global::<MeetingAppsStore>();
        let rows = s.get_apps();
        assert_eq!(rows.row_count(), 2);
        let polls = rows.row_data(1).unwrap();
        assert_eq!(polls.name, "Polls");
        assert_eq!(polls.app, "Forms");
        assert!(!polls.hosted);
        assert!(rows.row_data(0).unwrap().hosted);
        set_meeting_apps(
            &w,
            MeetingAppsView {
                loading: true,
                ..MeetingAppsView::default()
            },
        );
        assert!(s.get_loading());
        assert_eq!(s.get_apps().row_count(), 0);
    }
}
