//! Apps: the app bar on the rail, the "View more apps" flyout, the Store, and the built-in app
//! screens (Planner and To Do, Workflows, OneNote, Lists, Meeting Recaps), and the Loop window
//! that live Loop components open in (`loop_view.rs`).
//!
//! Reads go to the live services through `crates/apps` and `teams_proto`; in demo mode they come
//! from `fixtures`. Changes (add, remove or update an app, pin, tasks, flows, pages, list items)
//! are sent only after the user confirms in the dialog of `form.rs`, and the message that follows
//! is the service's answer. In demo mode and in the tests nothing is sent: `Apps::sent` logs the
//! requests that would have been.

mod bar;
mod browser_help;
mod cmd;
mod fixtures;
mod flows;
mod form;
#[cfg(test)]
mod live;
mod loop_view;
pub(crate) mod meeting_apps;
mod notes;
mod player;
mod recaps;
mod shop;
mod source;
mod tasks;
pub(crate) mod view;
mod webhost_open;

use super::Engine;
use crate::data::Pixels;
use app_store::{AppDefinition, Grants, InstalledApps};
pub use cmd::AppsCmd;
use std::collections::HashMap;
use std::sync::Arc;

/// The apps part of the engine's state.
#[derive(Default)]
pub struct Apps {
    installed: Option<InstalledApps>,
    policy: Option<app_store::AppPolicy>,
    collapsed: bool,
    flyout: bool,
    flyout_query: String,
    /// Bumped by every Open app, so one still waiting for the installed apps does not open
    /// after a later one.
    open_seq: u64,
    /// The pinned app that is open on the rail.
    active: String,
    /// Icons and screenshots by URL. `None` while loading, or when the download failed.
    images: HashMap<String, Option<Pixels>>,
    wanted: Vec<String>,
    /// Definitions fetched for the Store and the app pages.
    defs: HashMap<String, AppDefinition>,
    shop: shop::Shop,
    tasks: tasks::Tasks,
    flows: flows::Flows,
    notes: notes::Notes,
    lists: notes::Lists,
    recaps: recaps::Recaps,
    form: form::Form,
    /// The changes that were (offline: would have been) sent, as `METHOD url`.
    sent: Vec<String>,
    grants: Grants,
    /// Links that were opened (the tests read these; nothing is opened offline).
    opened: Vec<String>,
    /// The recording player window while it is open (see `player.rs`).
    player: Option<Arc<webhost::WebWindow>>,
    /// The Loop window while it is open (see `loop_view.rs`).
    loop_window: Option<Arc<webhost::WebWindow>>,
    /// The call window's Apps panel: the meeting's tabs (see `meeting_apps.rs`).
    meeting: meeting_apps::MeetingApps,
    /// The submit callback of the last task module opened in tests.
    #[cfg(test)]
    task_submit: Option<webhost_open::TaskSubmit>,
    /// Offline writes fail (the tests of what a refused change shows).
    #[cfg(test)]
    refuse_writes: bool,
    /// Offline, the reads that can fail in the tests fail (the Workflows template search).
    #[cfg(test)]
    refuse_reads: bool,
    /// Offline, the account has no Microsoft Teams connection for workflows.
    #[cfg(test)]
    no_teams_connection: bool,
    /// The flows created offline (demo, tests), as the service answered the create; the demo
    /// flow list ends with them.
    made_flows: Vec<serde_json::Value>,
}

impl Apps {
    /// The image at `url`, if it is loaded; asks for it otherwise.
    fn image(&mut self, url: &str) -> Option<Pixels> {
        // Only https icons: the download adds credentials for Microsoft hosts.
        if !url.starts_with("https://") {
            return None;
        }
        match self.images.get(url) {
            Some(p) => p.clone(),
            None => {
                self.images.insert(url.to_owned(), None);
                self.wanted.push(url.to_owned());
                None
            }
        }
    }

    /// The definition of an installed or Store app.
    fn def(&self, id: &str) -> Option<&AppDefinition> {
        self.installed
            .as_ref()
            .and_then(|i| i.definition(id))
            .or_else(|| self.defs.get(id))
    }
}

impl Engine {
    /// Loads the app bar in the background (called once the engine starts).
    pub(super) fn start_apps(self: &Arc<Self>) {
        let e = self.clone();
        tokio::spawn(async move {
            if let Err(err) = e.apps_cmd(AppsCmd::Load).await {
                tracing::warn!(%err, "app bar load failed");
            }
        });
    }

    pub(super) async fn apps_cmd(self: &Arc<Self>, cmd: AppsCmd) -> anyhow::Result<()> {
        use AppsCmd::*;
        match cmd {
            Load => self.apps_load().await,
            RailCollapse => {
                let mut a = self.apps.lock().unwrap();
                a.collapsed = !a.collapsed;
                drop(a);
                self.apps_push_rail();
                Ok(())
            }
            RailCollapsed(on) => {
                let mut a = self.apps.lock().unwrap();
                let changed = a.collapsed != on;
                a.collapsed = on;
                drop(a);
                if changed {
                    self.apps_push_rail();
                }
                Ok(())
            }
            Pin(id) => self.apps_pin(&id).await,
            Unpin(id) => self.apps_unpin(&id).await,
            Move(id, to) => self.apps_move(&id, to).await,
            Shortcut(n) => self.apps_shortcut(n).await,
            FlyoutOpen => self.apps_flyout(true, None).await,
            FlyoutClose => self.apps_flyout(false, None).await,
            FlyoutQuery(q) => self.apps_flyout(true, Some(q)).await,
            OpenApp(id) => self.apps_open(&id).await,
            StoreEnter => self.shop_enter().await,
            StoreOpen | StoreHome => self.shop_home().await,
            StoreSearch(q) => self.shop_search(q).await,
            StoreCategory(key) => self.shop_category(&key).await,
            StoreScope(s) => self.shop_scope(&s).await,
            StoreKind(k) => self.shop_kind(&k).await,
            AppPage(id) => self.shop_app(&id).await,
            AppAdd(target) => self.shop_add(&target).await,
            AppRemove(id) => self.shop_remove(&id).await,
            AppUpdate(id) => self.shop_update(&id).await,
            AppShare(id) => self.shop_share(&id),
            AppLink(what) => self.shop_link(&what),
            Manage => self.shop_manage().await,
            StoreSettings => self.shop_settings().await,
            Grant(app, perm, on) => self.shop_grant(&app, &perm, on),
            MeetingApps(thread) => self.meeting_apps_load(&thread).await,
            MeetingAppOpen(tab) => {
                self.meeting_app_open(&tab, webhost::FrameContext::SidePanel)
                    .await
            }
            MeetingAppStage(tab) => {
                self.meeting_app_open(&tab, webhost::FrameContext::MeetingStage)
                    .await
            }
            BrowserChoose => {
                self.browser_choose().await;
                Ok(())
            }
            BrowserGet => {
                self.browser_get();
                Ok(())
            }
            TasksEnter => self.tasks_enter().await,
            TasksNav(key) => self.tasks_nav(&key).await,
            TasksMode(mode) => self.tasks_mode(&mode),
            TasksRefresh => self.tasks_refresh().await,
            TaskNew => self.tasks_begin_new(),
            TaskFromMessage(text) => self.tasks_from_message(&text).await,
            TaskToggle(id) => self.tasks_toggle(&id).await,
            TaskEdit(id) => self.tasks_begin_edit(&id),
            TaskDelete(id) => self.tasks_begin_delete(&id),
            FlowsEnter => self.flows_enter().await,
            FlowDetails(id) => self.flows_details(&id).await,
            FlowsBack => {
                self.flows_back();
                Ok(())
            }
            FlowsRefresh => self.flows_refresh().await,
            FlowsChannel(channel) => self.flows_enter_channel(&channel).await,
            FlowsScope(mode) => self.flows_scope(&mode).await,
            FlowCopyLink(id) => self.flows_copy_link(&id).await,
            FlowMenu(id) => {
                self.flows_menu(&id);
                Ok(())
            }
            FlowEdit(id) => {
                self.flows_open_portal(&id, false);
                Ok(())
            }
            FlowManage(id) => {
                self.flows_open_portal(&id, true);
                Ok(())
            }
            FlowRename(id) => {
                self.flows_rename_start(&id);
                Ok(())
            }
            FlowRenameSave(text) => self.flows_rename_save(&text).await,
            FlowRenameCancel => {
                self.flows_rename_cancel();
                Ok(())
            }
            FlowDelete(id) => self.flows_begin_delete(&id),
            FlowRun(id) => self.flows_begin_run(&id),
            FlowToggle(id) => self.flows_begin_toggle(&id),
            FlowCreate(id) => {
                self.flows_create_start(&id);
                Ok(())
            }
            FlowCreateScratch => {
                self.flows_create_scratch();
                Ok(())
            }
            FlowCreateBack => {
                self.flows_create_back();
                Ok(())
            }
            FlowCreateTeam(group) => {
                self.flows_create_team(&group);
                Ok(())
            }
            FlowCreateChannel(id) => {
                self.flows_create_channel(&id);
                Ok(())
            }
            FlowCreateTyped => {
                self.flows_create_typed();
                Ok(())
            }
            FlowCreateSave(name) => self.flows_create_save(&name).await,
            FlowCreateHelp => {
                self.flows_create_help();
                Ok(())
            }
            NotesEnter => self.notes_enter().await,
            NotesNotebook(id) => self.notes_notebook(&id).await,
            NotesSection(id) => self.notes_section(&id).await,
            NotesPage(id) => self.notes_page(&id).await,
            NotesOpenWeb => self.notes_open_web(),
            PageNew => self.notes_begin_new_page(),
            ListsEnter => self.lists_enter().await,
            ListsSite(id) => self.lists_site(&id).await,
            ListsList(id) => self.lists_list(&id).await,
            ItemNew => self.lists_begin_item(None),
            ItemEdit(id) => self.lists_begin_item(Some(&id)),
            FormSubmit(text) => self.form_submit(&text).await,
            FormCancel => {
                self.form_cancel();
                Ok(())
            }
            FormChoice(id) => {
                self.form_choice(&id);
                Ok(())
            }
            FormLink => {
                self.form_link();
                Ok(())
            }
            RecapsEnter => self.recaps_enter().await,
            RecapsRefresh => self.recaps_refresh().await,
            RecapsQuery(q) => self.recaps_query(&q),
            RecapsOpen(key) => self.recaps_open(&key).await,
            RecapsHome => self.recaps_home(),
            RecapsPart(i) => self.recaps_part(i).await,
            RecapsTab(t) => self.recaps_tab(&t).await,
            RecapsWatch => self.recaps_watch(),
            RecapsShare => self.recaps_share(),
            RecapsNotes => self.recaps_notes(),
            RecapsWatchWeb => self.recaps_watch_web(),
            RecapsPlay(url) => self.recaps_play_link(&url),
            RecapsTranscript => self.recaps_watch(),
            RecapsFile(url) => self.recaps_file(&url),
            RecapsChat(thread) => self.recaps_chat(&thread).await,
        }
    }

    /// Opens a link in the system browser. Offline (demo and tests) it is only recorded.
    pub(super) fn apps_open_link(&self, url: &str) {
        if !url.starts_with("https://") {
            return;
        }
        self.apps.lock().unwrap().opened.push(url.to_owned());
        if !self.apps_offline() {
            let _ = crate::external::open(url);
        }
    }

    /// Starts the downloads of the icons and screenshots the last build asked for. The views are
    /// pushed again when one arrives.
    pub(super) fn apps_fetch_images(self: &Arc<Self>) {
        if self.apps_offline() {
            return;
        }
        let urls = std::mem::take(&mut self.apps.lock().unwrap().wanted);
        for url in urls {
            let e = self.clone();
            tokio::spawn(async move {
                let bytes = e.client.bytes(&url, &[], 4 * 1024 * 1024).await;
                let px = match bytes {
                    Ok(b) => {
                        super::util::decode_limited(move || super::util::decode_image(&b, 480, 320))
                            .await
                            .flatten()
                    }
                    Err(err) => {
                        tracing::debug!(%err, "app image download failed");
                        None
                    }
                };
                if px.is_some() {
                    e.apps.lock().unwrap().images.insert(url, px);
                    e.apps_push_rail();
                    e.shop_push();
                }
            });
        }
    }
}

#[cfg(test)]
impl Engine {
    /// Links the app screens opened, oldest first.
    pub(crate) fn apps_opened(&self) -> Vec<String> {
        self.apps.lock().unwrap().opened.clone()
    }

    /// The changes the app screens sent (offline: would have sent), oldest first.
    pub(crate) fn apps_sent(&self) -> Vec<String> {
        self.apps.lock().unwrap().sent.clone()
    }

    /// Makes the offline writes fail from now on, as a live 500 would.
    pub(crate) fn apps_refuse_writes(&self, on: bool) {
        self.apps.lock().unwrap().refuse_writes = on;
    }

    /// Makes the offline reads that can fail in the tests fail from now on.
    pub(crate) fn apps_refuse_reads(&self, on: bool) {
        self.apps.lock().unwrap().refuse_reads = on;
    }

    /// Offline, the account has (`false`) or lacks (`true`) a Microsoft Teams connection for
    /// workflows from now on.
    pub(crate) fn apps_no_teams_connection(&self, on: bool) {
        self.apps.lock().unwrap().no_teams_connection = on;
    }
}
