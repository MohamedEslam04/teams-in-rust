//! The call window's Apps panel (gap CALL-10): a meeting's apps (Whiteboard, Polls/Forms, Q&A,
//! Notes/Loop, installed meeting apps) opened in the web host while the call goes on.
//!
//! The apps are the meeting chat's tabs (Graph `chats/{thread}/tabs?$expand=teamsApp`). A tab with
//! an https `contentUrl` opens in a web host window with TeamsJS told it runs in the meeting:
//! frame context `sidePanel` (a narrow window beside the call) or `meetingStage` (a large one),
//! `meetingId` and `chatId` in the context and the URL. The app's definition (fetched once per
//! meeting) gives its SSO resource, valid domains and whether it is Microsoft's own, as for a
//! personal tab (`webhost_open.rs`). A tab without a page opens in the browser.
//!
//! `meeting.shareAppContentToStage` from a side panel opens the page on IronTeams's own stage
//! window and tells the app the meeting stage itself is not shared yet: IronTeams's call does
//! not start the content-sharing session that shows it to everyone (the session's identifier is
//! `webhost::stage::StageContent`). UNVERIFIED live: every app here; the tabs read is the one
//! Meeting Recaps already makes.

use super::Engine;
use super::webhost_open::{WebTarget, Who, grants_from_text, target_in};
use app_store::{AppDefinition, Grants};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::sync::Arc;
use teams_proto::channel_tabs::ChannelTab;
use webhost::{FrameContext, HostRequest, MeetingContext, SdkError};

/// teams-js `ErrorCode.NOT_SUPPORTED_IN_CURRENT_CONTEXT`.
const NOT_IN_THIS_CONTEXT: i64 = 501;

/// One row of the panel.
#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct MeetingAppItem {
    /// The tab's id (what the row sends back).
    pub id: String,
    pub name: String,
    /// The app's name when it is not the tab's.
    pub app: String,
    /// Opens in the web host (else in the browser).
    pub hosted: bool,
}

/// What the panel shows.
#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct MeetingAppsView {
    pub loading: bool,
    pub note: String,
    pub apps: Vec<MeetingAppItem>,
}

/// The panel's state: the meeting it lists and its tabs.
#[derive(Default)]
pub(crate) struct MeetingApps {
    thread: String,
    tabs: Vec<ChannelTab>,
    /// The tabs' app definitions, by app id.
    defs: HashMap<String, AppDefinition>,
    /// Bumped by each read, so an answer for an earlier meeting is dropped.
    seq: u64,
}

/// Whether a tab has a page the web host can show.
fn hosted(tab: &ChannelTab) -> bool {
    tab.content_url.starts_with("https://")
}

/// The panel's rows, in the meeting's tab order.
pub(super) fn items(tabs: &[ChannelTab]) -> Vec<MeetingAppItem> {
    tabs.iter()
        .map(|t| MeetingAppItem {
            id: t.id.clone(),
            name: t.name.clone(),
            app: if t.app_name.eq_ignore_ascii_case(&t.name) {
                String::new()
            } else {
                t.app_name.clone()
            },
            hosted: hosted(t),
        })
        .collect()
}

/// A stand-in definition for a tab whose app the service did not describe: the page still opens,
/// without SSO, valid domains or device permissions.
fn bare_definition(tab: &ChannelTab) -> Option<AppDefinition> {
    let id = if tab.app_id.is_empty() {
        &tab.id
    } else {
        &tab.app_id
    };
    let name = if tab.app_name.is_empty() {
        &tab.name
    } else {
        &tab.app_name
    };
    AppDefinition::parse(&json!({ "id": id, "name": name }))
}

/// The web host target for a meeting tab in `frame` (side panel or stage), or `None` when the tab
/// has no https page. Only the side panel may ask to share to the stage, as in Teams.
pub(super) fn plan_meeting_tab(
    tab: &ChannelTab,
    def: &AppDefinition,
    thread: &str,
    frame: FrameContext,
    who: &Who,
    grants: &Grants,
) -> Option<WebTarget> {
    if !hosted(tab) {
        return None;
    }
    let meeting = MeetingContext {
        chat_id: thread.to_owned(),
        message_id: String::new(),
        can_share_to_stage: frame == FrameContext::SidePanel,
    };
    let entity = if tab.entity_id.is_empty() {
        &tab.id
    } else {
        &tab.entity_id
    };
    let title = match frame {
        FrameContext::MeetingStage => format!("{} (stage)", tab.name),
        _ => tab.name.clone(),
    };
    let mut t = target_in(
        def,
        entity,
        &tab.content_url,
        &title,
        who,
        grants,
        Some(meeting),
    )?;
    t.shim.frame_context = frame;
    Some(t)
}

/// The stage window for a page a side panel app shares (`meeting.shareAppContentToStage`): the
/// side panel's app and meeting, `url` on the stage, which cannot share again.
pub(super) fn stage_target(side: &WebTarget, url: &str) -> WebTarget {
    let mut t = side.clone();
    t.url = url.to_owned();
    t.title = format!("{} (stage)", side.title);
    t.shim.frame_context = FrameContext::MeetingStage;
    if let Some(m) = t.shim.context.meeting.as_mut() {
        m.can_share_to_stage = false;
    }
    t
}

/// The window size for a frame: narrow beside the call, large for the stage.
fn window_size(frame: FrameContext) -> (u32, u32) {
    match frame {
        FrameContext::SidePanel => (420, 860),
        _ => (1280, 800),
    }
}

impl Engine {
    /// Reads the meeting chat's tabs (and their apps' definitions) for the Apps panel.
    pub(super) async fn meeting_apps_load(self: &Arc<Self>, thread: &str) -> anyhow::Result<()> {
        let seq = {
            let mut a = self.apps.lock().unwrap();
            a.meeting.seq += 1;
            a.meeting.thread = thread.to_owned();
            a.meeting.tabs.clear();
            a.meeting.seq
        };
        if thread.is_empty() {
            self.ui.meeting_apps(MeetingAppsView {
                note: "This call has no meeting chat, so it has no apps.".into(),
                ..MeetingAppsView::default()
            });
            return Ok(());
        }
        self.ui.meeting_apps(MeetingAppsView {
            loading: true,
            ..MeetingAppsView::default()
        });
        let tabs = if self.apps_offline() {
            Ok(teams_proto::channel_tabs::parse_tabs(
                &super::fixtures::meeting_tabs(),
            ))
        } else {
            self.client.chat_tabs(thread).await
        };
        let tabs = match tabs {
            Ok(tabs) => tabs,
            Err(err) => {
                tracing::info!(%err, "meeting tabs not read");
                if self.apps.lock().unwrap().meeting.seq == seq {
                    self.ui.meeting_apps(MeetingAppsView {
                        note: format!("Could not read the meeting's apps: {err}"),
                        ..MeetingAppsView::default()
                    });
                }
                return Ok(());
            }
        };
        let missing: Vec<String> = {
            let a = self.apps.lock().unwrap();
            let mut ids: Vec<String> = tabs
                .iter()
                .map(|t| t.app_id.clone())
                .filter(|id| !id.is_empty() && a.def(id).is_none())
                .filter(|id| !a.meeting.defs.contains_key(id))
                .collect();
            ids.sort();
            ids.dedup();
            ids
        };
        let fetched = if self.apps_offline() || missing.is_empty() {
            Vec::new()
        } else {
            let ids: Vec<&str> = missing.iter().map(String::as_str).collect();
            app_store::definitions(&self.client, &ids)
                .await
                .unwrap_or_else(|err| {
                    tracing::info!(%err, "meeting app definitions not read");
                    Vec::new()
                })
        };
        let rows = items(&tabs);
        {
            let mut a = self.apps.lock().unwrap();
            if a.meeting.seq != seq {
                return Ok(());
            }
            for d in fetched {
                a.meeting.defs.insert(d.id.clone(), d);
            }
            a.meeting.tabs = tabs;
        }
        tracing::debug!(tabs = rows.len(), "meeting apps read");
        self.ui.meeting_apps(MeetingAppsView {
            note: if rows.is_empty() {
                "This meeting has no apps yet. Add them in Teams (+ in the meeting).".into()
            } else {
                String::new()
            },
            apps: rows,
            ..MeetingAppsView::default()
        });
        Ok(())
    }

    /// Opens a meeting tab beside the call or on the stage; a tab without a page opens in the
    /// browser.
    pub(super) async fn meeting_app_open(
        self: &Arc<Self>,
        tab_id: &str,
        frame: FrameContext,
    ) -> anyhow::Result<()> {
        let (tab, thread, def) = {
            let a = self.apps.lock().unwrap();
            let Some(tab) = a.meeting.tabs.iter().find(|t| t.id == tab_id).cloned() else {
                anyhow::bail!("That app is no longer in this meeting.");
            };
            let def = a
                .meeting
                .defs
                .get(&tab.app_id)
                .or_else(|| a.def(&tab.app_id))
                .cloned();
            (tab, a.meeting.thread.clone(), def)
        };
        let Some(def) = def.or_else(|| bare_definition(&tab)) else {
            anyhow::bail!("This app cannot be opened.");
        };
        let grants = if self.apps_offline() {
            Grants::default()
        } else {
            grants_from_text(super::shop::read_grants_file().as_deref())
        };
        let Some(target) = plan_meeting_tab(&tab, &def, &thread, frame, &self.apps_who(), &grants)
        else {
            self.apps_open_link(&tab.open_url);
            return Ok(());
        };
        self.meeting_window(target, frame);
        Ok(())
    }

    /// Opens `target` in a web host window of its own. Demo mode and tests only record
    /// `web-host:<frame>:<url>`.
    fn meeting_window(self: &Arc<Self>, target: WebTarget, frame: FrameContext) {
        self.apps.lock().unwrap().opened.push(format!(
            "web-host:{}:{}",
            frame.as_str(),
            target.url
        ));
        if self.apps_offline() || crate::external::suppressed() {
            return;
        }
        tracing::debug!(app = %target.shim.context.app_id, frame = frame.as_str(), "opening a meeting app");
        let e = self.clone();
        tokio::spawn(async move {
            let fallback = target.url.clone();
            if let Err(err) = e.run_meeting_window(target, frame).await {
                tracing::warn!(%err, "meeting app did not open");
                if matches!(err, webhost::Error::NoBrowser) {
                    e.browser_help();
                    e.apps_open_link(&fallback);
                } else {
                    e.ui.banner(format!("Could not open the meeting app: {err}"));
                }
            }
        });
    }

    async fn run_meeting_window(
        self: &Arc<Self>,
        target: WebTarget,
        frame: FrameContext,
    ) -> webhost::Result<()> {
        let mut opts = self.host_options(&target)?;
        opts.size = Some(window_size(frame));
        if frame == FrameContext::SidePanel {
            let e = self.clone();
            let side = target.clone();
            let host: webhost::HostCallback = Arc::new(
                move |req: HostRequest| -> webhost::BoxFuture<Result<Value, SdkError>> {
                    let result = e.meeting_host_request(&side, req);
                    Box::pin(async move { result })
                },
            );
            opts.host = Some(host);
        }
        let win = webhost::open(&target.url, opts).await?;
        win.closed().await;
        Ok(())
    }

    /// Answers a side panel app's meeting call.
    fn meeting_host_request(
        self: &Arc<Self>,
        side: &WebTarget,
        req: HostRequest,
    ) -> Result<Value, SdkError> {
        match req {
            HostRequest::ShareToStage { url, .. } => {
                tracing::info!(app = %side.shim.context.app_id, "app asked to share to the stage");
                self.meeting_window(stage_target(side, &url), FrameContext::MeetingStage);
                Err(SdkError {
                    code: NOT_IN_THIS_CONTEXT,
                    message: "IronTeams opened it on your own stage window; it does not share \
                              apps to the meeting's stage yet"
                        .into(),
                })
            }
            HostRequest::StopSharingToStage => Ok(json!(true)),
            HostRequest::StageSharingState => Ok(json!({ "isAppSharing": false })),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const THREAD: &str = "19:meeting_abc@thread.v2";

    fn tabs() -> Vec<ChannelTab> {
        teams_proto::channel_tabs::parse_tabs(&super::super::fixtures::meeting_tabs())
    }

    fn who() -> Who {
        Who {
            display_name: Some("Me".into()),
            self_mri: Some("8:orgid:user-oid".into()),
            tenant: "tenant-1".into(),
        }
    }

    fn whiteboard() -> AppDefinition {
        AppDefinition::parse(&json!({
            "id": webhost::stage::WHITEBOARD_APP_ID,
            "name": "Whiteboard",
            "isMicrosoftOwned": true,
            "validDomains": ["whiteboard.example.invalid"],
            "webApplicationInfo": {"id": "wb", "resource": "https://whiteboard.office.com"},
        }))
        .unwrap()
    }

    #[test]
    fn rows_name_the_tab_its_app_and_whether_it_is_hosted() {
        let rows = items(&tabs());
        assert_eq!(rows.len(), 3);
        assert_eq!(
            rows[0],
            MeetingAppItem {
                id: "tab-wb".into(),
                name: "Whiteboard".into(),
                app: String::new(),
                hosted: true,
            }
        );
        assert_eq!(rows[1].app, "Meeting notes");
        assert!(rows[1].hosted);
        assert_eq!(rows[2].name, "Polls");
        assert!(!rows[2].hosted, "no contentUrl: the browser");
    }

    #[test]
    fn a_side_panel_tab_runs_in_the_meeting_with_its_ids_filled() {
        let tab = &tabs()[0];
        let t = plan_meeting_tab(
            tab,
            &whiteboard(),
            THREAD,
            FrameContext::SidePanel,
            &who(),
            &Grants::default(),
        )
        .expect("an https page");
        assert_eq!(t.shim.frame_context, FrameContext::SidePanel);
        let m = t.shim.context.meeting.clone().expect("a meeting");
        assert_eq!(m.chat_id, THREAD);
        assert!(m.can_share_to_stage);
        assert_eq!(t.shim.context.entity_id, "board-1");
        assert_eq!(
            t.url,
            "https://whiteboard.example.invalid/meeting?board=board-1\
             &m=MCMxOTptZWV0aW5nX2FiY0B0aHJlYWQudjIjMA%3D%3D"
        );
        // Microsoft's app: its https SSO resource is served (webhost::first_party).
        assert!(t.shim.first_party);
        assert_eq!(
            t.shim.sso_resource.as_deref(),
            Some("https://whiteboard.office.com")
        );
        assert_eq!(t.title, "Whiteboard");
    }

    #[test]
    fn a_stage_tab_cannot_share_again_and_is_titled_as_the_stage() {
        let tab = &tabs()[0];
        let t = plan_meeting_tab(
            tab,
            &whiteboard(),
            THREAD,
            FrameContext::MeetingStage,
            &who(),
            &Grants::default(),
        )
        .unwrap();
        assert_eq!(t.shim.frame_context, FrameContext::MeetingStage);
        assert!(!t.shim.context.meeting.unwrap().can_share_to_stage);
        assert_eq!(t.title, "Whiteboard (stage)");
    }

    #[test]
    fn sharing_to_the_stage_keeps_the_app_and_meeting_on_a_stage_window() {
        let side = plan_meeting_tab(
            &tabs()[0],
            &whiteboard(),
            THREAD,
            FrameContext::SidePanel,
            &who(),
            &Grants::default(),
        )
        .unwrap();
        let stage = stage_target(&side, "https://whiteboard.example.invalid/board/1");
        assert_eq!(stage.url, "https://whiteboard.example.invalid/board/1");
        assert_eq!(stage.shim.frame_context, FrameContext::MeetingStage);
        assert_eq!(stage.shim.allowed_origins, side.shim.allowed_origins);
        assert_eq!(stage.shim.sso_resource, side.shim.sso_resource);
        let m = stage.shim.context.meeting.unwrap();
        assert_eq!(m.chat_id, THREAD);
        assert!(!m.can_share_to_stage);
        assert_eq!(stage.title, "Whiteboard (stage)");
    }

    #[test]
    fn an_unknown_app_still_opens_without_sso_and_a_tab_without_a_page_does_not() {
        let tabs = tabs();
        let notes = &tabs[1];
        let def = bare_definition(notes).unwrap();
        assert_eq!(def.id, "notes");
        let t = plan_meeting_tab(
            notes,
            &def,
            THREAD,
            FrameContext::SidePanel,
            &who(),
            &Grants::default(),
        )
        .unwrap();
        assert_eq!(
            t.url,
            "https://loop.example.invalid/notes?c=19%3Ameeting_abc%40thread.v2"
        );
        assert!(!t.shim.first_party);
        assert_eq!(t.shim.sso_resource, None);
        let polls = &tabs[2];
        let def = bare_definition(polls).unwrap();
        assert!(
            plan_meeting_tab(
                polls,
                &def,
                THREAD,
                FrameContext::SidePanel,
                &who(),
                &Grants::default()
            )
            .is_none()
        );
    }

    #[test]
    fn side_panels_are_narrow_and_the_stage_is_large() {
        assert_eq!(window_size(FrameContext::SidePanel), (420, 860));
        assert_eq!(window_size(FrameContext::MeetingStage), (1280, 800));
    }
}
