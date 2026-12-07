//! Workflows (Power Automate), laid out like Teams web's channel › Workflows dialog: "Your
//! workflows" with the filter tabs (Available in this channel / Workflows, when it was opened from
//! a channel: channel header › More › Workflows), one row per flow with a `…` menu (Edit and
//! Manage open Power Automate in the browser; Run for a manual flow, Copy webhook link for a
//! webhook flow, Turn off or on, Details, Delete), and a flow's Details page (the name with an
//! inline Rename, the status, how it starts, its run history). The write requests are UNVERIFIED
//! against a real account (see `teams_proto::workflows`); a refusal is shown in plain words and
//! the raw answer goes to the log.
//!
//! A webhook link is a secret (its `sig` is the whole protection): it goes from the answer to the
//! clipboard and nowhere else. It is never put in a banner, a dialog, the log or the state.
//!
//! "Create a workflow" (the template cards and the create form) is in `create`.

mod create;

use super::form::{self, Pending};
use super::view::{FlowRow, FlowsData, Nav, Row, day, duration, moment};
use crate::backend::Engine;
use std::sync::Arc;
use teams_proto::workflows::{
    Flow, FlowEnvironment, FlowRun, channel_flow_ids, delete_request, flow_key, flow_name,
    run_request, start_request, stop_request,
};

/// The channel the list was opened from.
#[derive(Default)]
struct Scope {
    group: String,
    channel: String,
    /// `Team › Channel`.
    name: String,
    team_name: String,
    channel_name: String,
    /// The flows that post to the channel, by [`flow_key`] (the scoped answer may name a flow
    /// in another form than the plain list). `None` until asked, or when it cannot be told
    /// (then every flow is listed, with a note).
    ids: Option<Vec<String>>,
    /// The channel's flows were asked for (answered or failed).
    checked: bool,
}

#[derive(Default)]
pub struct Flows {
    loaded: bool,
    env: Option<FlowEnvironment>,
    flows: Vec<Flow>,
    selected: Option<String>,
    runs: Vec<FlowRun>,
    status: String,
    loading: bool,
    runs_loading: bool,
    scope: Option<Scope>,
    /// The user asked for every flow although the list was opened from a channel.
    show_all: bool,
    /// Work the user is waiting for (`Deleting <name>…`); empty when nothing is out.
    busy: String,
    /// What the last action came to, shown on the screen for a few seconds (the banner of the
    /// chat views is not on the app screens).
    notice: String,
    /// The Details page of `selected` is open; otherwise the list is.
    details: bool,
    /// The flow whose `…` menu is open.
    menu: Option<String>,
    /// The name of the open flow is in an edit box on its Details page.
    renaming: bool,
    /// Why the typed name cannot be saved, shown under the box; empty when it can.
    rename_error: String,
    /// "Create a workflow": the templates and the create form.
    create: create::Create,
    /// The flow just created: its Details page says the webhook is ready, until it is left.
    created: Option<String>,
    /// The flow just created, kept in the list until the service lists it (a new flow can take a
    /// moment to show up there), with the channel it posts to.
    fresh: Option<(Flow, String, String)>,
}

/// Power Automate in the browser: Edit and Manage open a flow there.
const PORTAL: &str = "https://make.powerautomate.com/environments";

/// A flow in Power Automate: its designer (`manage` false) or its own page there.
fn portal_link(env: &str, id: &str, manage: bool) -> String {
    let page = if manage { "details" } else { "edit" };
    format!("{PORTAL}/{env}/flows/{}/{page}", flow_name(id))
}

/// What a refused rename says (the old name is back).
const RENAME_FAILED: &str = "Could not rename the workflow. Try again later.";

/// How long a [`Flows::notice`] stays on the screen.
const NOTICE_SECS: u64 = 8;

fn busy_delete_text(name: &str) -> String {
    format!("Deleting {name}…")
}

/// The service's answer can be raw JSON (a live 500): it goes to the log, never to the screen.
fn delete_failed_text(name: &str) -> String {
    format!("Could not delete {name}. Try again later.")
}

/// `Button` as `Manual button`, `Recurrence` as `Scheduled`, a webhook trigger (`TeamsWebhook`,
/// `TeamsWebhookV2`, `Http`) as `Webhook`, and so on.
fn trigger_text(t: Option<&str>) -> String {
    match t.unwrap_or_default() {
        "" => "Unknown trigger".into(),
        "Button" | "Manual" | "Request" => "Manual button".into(),
        "Recurrence" => "Scheduled".into(),
        k if k.starts_with("TeamsWebhook") || k == "Http" => "Webhook".into(),
        other => other.to_owned(),
    }
}

fn run_tone(status: &str) -> &'static str {
    match status {
        "Succeeded" => "ok",
        "Failed" | "TimedOut" => "bad",
        "Running" | "Waiting" => "warn",
        _ => "",
    }
}

/// How the channel's flows met the plain list (for the log): found by the same id, found only
/// by [`flow_key`] (another id form or letter case), found only by name and creation time (a
/// different id altogether), or missing and added from the scoped answer (their names).
/// `odd_ids` are the scoped ids that did not match exactly, as the answer gave them (flow ids
/// only, never a link).
#[derive(Debug, Default, PartialEq, Eq)]
struct ScopeMatch {
    exact: usize,
    by_key: usize,
    by_name: usize,
    added: Vec<String>,
    odd_ids: Vec<String>,
}

/// The listed flow that is `s` under an id that shares nothing with its own: the only one with
/// its display name and creation time, else the only one with its display name. Its key, or
/// `None`.
fn twin_key(flows: &[Flow], s: &Flow) -> Option<String> {
    if s.display_name.is_empty() {
        return None;
    }
    let named: Vec<&Flow> = flows
        .iter()
        .filter(|f| f.display_name == s.display_name)
        .collect();
    let only = |v: &[&Flow]| (v.len() == 1).then(|| v[0].key());
    if s.created_ms.is_some() {
        let born: Vec<&Flow> = named
            .iter()
            .copied()
            .filter(|f| f.created_ms == s.created_ms)
            .collect();
        if let Some(k) = only(&born) {
            return Some(k);
        }
    }
    only(&named)
}

/// Puts the channel's flows in the list. Each id of `ids` (from the scoped answer `scoped`, see
/// `channel_flow_ids`) is matched to a flow of `flows`: by the same id, else by any of the
/// scoped flow's [`Flow::keys`] (its id or an alias, as [`flow_key`]), else by name and creation
/// time ([`twin_key`]); a flow the plain list lacks (one shared with the user, say) is added
/// from `scoped`, its id cut to [`flow_name`] so its runs and writes work. Returns the keys of
/// the listed flows the list is narrowed by, and how the ids matched.
fn adopt_scope(
    flows: &mut Vec<Flow>,
    scoped: &[Flow],
    ids: &[String],
) -> (Vec<String>, ScopeMatch) {
    let mut keys: Vec<String> = Vec::new();
    let mut m = ScopeMatch::default();
    for id in ids {
        let theirs = scoped.iter().find(|s| s.id == *id);
        let found = if let Some(f) = flows.iter().find(|f| f.id == *id) {
            m.exact += 1;
            f.key()
        } else {
            m.odd_ids.push(id.clone());
            let wanted = theirs.map_or_else(|| vec![flow_key(id)], Flow::keys);
            if let Some(f) = flows
                .iter()
                .find(|f| f.keys().iter().any(|k| wanted.contains(k)))
            {
                m.by_key += 1;
                f.key()
            } else if let Some(twin) = theirs.and_then(|s| twin_key(flows, s)) {
                m.by_name += 1;
                twin
            } else if let Some(s) = theirs {
                let mut add = s.clone();
                add.id = flow_name(&s.id).to_owned();
                m.added.push(add.id.clone());
                let k = add.key();
                flows.push(add);
                k
            } else {
                flow_key(id)
            }
        };
        if !keys.contains(&found) {
            keys.push(found);
        }
    }
    (keys, m)
}

/// A flow with a button trigger can be run by hand.
fn is_manual(f: &Flow) -> bool {
    matches!(f.trigger.as_deref(), Some("Button" | "Manual" | "Request"))
}

/// A flow that is on or off (not suspended by the service) can be turned off or on.
fn can_toggle(f: &Flow) -> bool {
    matches!(f.state.as_str(), "Started" | "Stopped")
}

/// The `…` menu of a flow in the list, as Teams web has it (Edit, Manage, Turn off or on,
/// Details, Delete), with Run for a manual flow that is on and Copy webhook link for a webhook
/// flow. Each key is the command the entry sends with the flow's id.
fn menu_items(f: &Flow) -> Vec<Nav> {
    let mut v = vec![
        Nav::new("flow-edit", "Edit"),
        Nav::new("flow-manage", "Manage"),
    ];
    if f.is_on() && is_manual(f) {
        v.push(Nav::new("flow-run", "Run"));
    }
    if f.is_webhook() {
        v.push(Nav::new("flow-copy-link", "Copy webhook link"));
    }
    if can_toggle(f) {
        v.push(Nav::new(
            "flow-toggle",
            if f.is_on() { "Turn off" } else { "Turn on" },
        ));
    }
    v.push(Nav::new("flow-details", "Details"));
    v.push(Nav::new("flow-delete", "Delete"));
    v
}

/// Which "How to run this workflow" text the Details page shows (the screen has the words):
/// `webhook`, `manual`, `schedule`, or empty when there is nothing to say.
fn how_to_run(f: &Flow) -> &'static str {
    if f.is_webhook() {
        "webhook"
    } else if is_manual(f) {
        "manual"
    } else if f.trigger.as_deref() == Some("Recurrence") {
        "schedule"
    } else {
        ""
    }
}

/// A flow as the list (and its Details page) shows it.
fn flow_row(f: &Flow, selected: bool) -> FlowRow {
    FlowRow {
        id: f.id.clone(),
        title: f.display_name.clone(),
        kind: trigger_text(f.trigger.as_deref()),
        actions: i32::try_from(f.action_count).unwrap_or(i32::MAX),
        modified: f.modified_ms.map(day).unwrap_or_default(),
        on: f.is_on(),
        selected,
    }
}

/// A typed workflow name, trimmed, or the hint shown under the box when it cannot be saved.
fn check_name(typed: &str) -> Result<String, &'static str> {
    let name = typed.trim();
    if name.is_empty() {
        return Err("Give the workflow a name.");
    }
    if name.chars().count() > 255 {
        return Err("A name can have 255 characters at most.");
    }
    Ok(name.to_owned())
}

/// The name to send for the one typed in the Rename box: `Ok(None)` when it did not change,
/// `Err` with the hint shown under the box when it cannot be saved.
fn check_rename(old: &str, typed: &str) -> Result<Option<String>, &'static str> {
    let name = check_name(typed)?;
    Ok((name != old).then_some(name))
}

impl Flows {
    /// The flows the list shows: the channel's when it was opened from one (and the service
    /// could tell which they are), else all of them.
    fn visible(&self) -> Vec<&Flow> {
        match &self.scope {
            Some(Scope { ids: Some(ids), .. }) if !self.show_all => self
                .flows
                .iter()
                .filter(|f| ids.contains(&f.key()))
                .collect(),
            _ => self.flows.iter().collect(),
        }
    }

    /// Keeps the Details page open while its flow is still listed, else goes back to the list.
    /// Returns the open flow.
    fn keep_open(&mut self) -> Option<String> {
        let open = {
            let v = self.visible();
            self.selected
                .as_ref()
                .filter(|s| self.details && v.iter().any(|f| f.id == **s))
                .cloned()
        };
        if open.is_none() {
            self.close_details();
        }
        open
    }

    /// Keeps the flow just created in the list until the service lists it (by any of its keys),
    /// and under the channel it was made for. Once listed, the listed flow is the open one.
    fn keep_fresh(&mut self) {
        let Some((new, group, channel)) = self.fresh.clone() else {
            return;
        };
        let keys = new.keys();
        // The kept copy itself (still in the list) is not the service listing it.
        let listed = self
            .flows
            .iter()
            .find(|f| f.keys().iter().any(|k| keys.contains(k)))
            .map(|f| (f.id.clone(), *f == new));
        let key = match listed {
            Some((_, true)) => new.key(),
            Some((id, false)) => {
                for open in [&mut self.selected, &mut self.created] {
                    if open.as_deref() == Some(new.id.as_str()) {
                        *open = Some(id.clone());
                    }
                }
                self.fresh = None;
                flow_key(&id)
            }
            None => {
                self.flows.push(new.clone());
                new.key()
            }
        };
        if let Some(ids) = self
            .scope
            .as_mut()
            .filter(|s| s.group == group && s.channel == channel)
            .and_then(|s| s.ids.as_mut())
            && !ids.contains(&key)
        {
            ids.push(key);
        }
    }

    /// Back to the list: no flow open, no edit box.
    fn close_details(&mut self) {
        self.details = false;
        self.selected = None;
        self.runs.clear();
        self.runs_loading = false;
        self.renaming = false;
        self.rename_error.clear();
        self.created = None;
    }

    pub fn data(&self) -> FlowsData {
        let visible = self.visible();
        let flows = visible
            .iter()
            .map(|f| flow_row(f, self.selected.as_deref() == Some(f.id.as_str())))
            .collect();
        let runs = self
            .runs
            .iter()
            .map(|r| Row {
                id: r.id.clone(),
                title: r
                    .start_ms
                    .map(moment)
                    .unwrap_or_else(|| "Unknown time".into()),
                subtitle: match (r.start_ms, r.end_ms) {
                    (Some(s), Some(e)) => duration(s, e),
                    _ => String::new(),
                },
                meta: r.trigger.clone().unwrap_or_default(),
                badge: r.status.clone(),
                tone: run_tone(&r.status),
                ..Default::default()
            })
            .collect();
        let selected = visible
            .iter()
            .copied()
            .find(|f| self.details && self.selected.as_deref() == Some(f.id.as_str()));
        let menu = visible
            .iter()
            .copied()
            .find(|f| self.menu.as_deref() == Some(f.id.as_str()));
        let narrowed = self
            .scope
            .as_ref()
            .filter(|s| s.ids.is_some())
            .map(|s| s.name.as_str());
        let status = if !self.status.is_empty() {
            self.status.clone()
        } else if self.loaded && !self.loading && visible.is_empty() {
            // "No workflow posts here" only when the channel's answer was empty; flows named
            // there but not in the list are a mismatch, not an empty channel.
            match self.scope.as_ref().filter(|_| !self.show_all) {
                Some(Scope {
                    ids: Some(ids),
                    name,
                    ..
                }) if ids.is_empty() => format!("No workflow posts to {name}."),
                Some(Scope {
                    ids: Some(_), name, ..
                }) => format!(
                    "Could not show the workflows that post to {name}. The Workflows tab lists all of them."
                ),
                _ => "You have no flows.".into(),
            }
        } else if let Some(s) = self
            .scope
            .as_ref()
            .filter(|s| s.checked && s.ids.is_none() && !self.loading)
        {
            format!(
                "Could not tell which workflows post to {}. Showing all of them.",
                s.name
            )
        } else if selected.is_some() && !self.runs_loading && self.runs.is_empty() {
            "This flow has not run yet.".into()
        } else {
            String::new()
        };
        FlowsData {
            flows,
            runs,
            environment: self
                .env
                .as_ref()
                .map(|e| e.display_name.clone())
                .unwrap_or_default(),
            selected_name: selected.map(|f| f.display_name.clone()).unwrap_or_default(),
            selected_id: selected.map(|f| f.id.clone()).unwrap_or_default(),
            status,
            busy: self.busy.clone(),
            notice: self.notice.clone(),
            loading: self.loading || self.runs_loading,
            can_run: selected.is_some_and(|f| f.is_on() && is_manual(f)),
            can_toggle: selected.is_some_and(can_toggle),
            selected_on: selected.is_some_and(|f| f.is_on()),
            can_copy_link: selected.is_some_and(|f| f.is_webhook()),
            can_edit: selected.is_some() && self.env.is_some(),
            details: selected.is_some(),
            selected_flow: selected.map(|f| flow_row(f, true)).unwrap_or_default(),
            how_to_run: selected.map(how_to_run).unwrap_or_default(),
            created: selected.is_some_and(|f| self.created.as_deref() == Some(f.id.as_str())),
            create: self.create.data(self.env.is_some(), self.loading),
            renaming: selected.is_some() && self.renaming,
            rename_error: if selected.is_some() && self.renaming {
                self.rename_error.clone()
            } else {
                String::new()
            },
            menu_id: menu.map(|f| f.id.clone()).unwrap_or_default(),
            menu: menu.map(menu_items).unwrap_or_default(),
            scope_mode: match (&self.scope, narrowed) {
                (Some(_), Some(_)) if self.show_all => "all",
                (Some(_), Some(_)) => "here",
                _ => "",
            }
            .into(),
            scope_name: self
                .scope
                .as_ref()
                .map(|s| s.name.clone())
                .unwrap_or_default(),
        }
    }
}

impl Engine {
    fn flows_push(self: &Arc<Self>) {
        let data = self.apps.lock().unwrap().flows.data();
        self.ui.apps_flows(data);
    }

    fn flows_edit(self: &Arc<Self>, f: impl FnOnce(&mut Flows)) {
        f(&mut self.apps.lock().unwrap().flows);
        self.flows_push();
    }

    /// Says what an action came to: in the banner (as the other app screens do) and as a note
    /// on the Workflows screen, which covers the banner, for a few seconds.
    fn flows_say(self: &Arc<Self>, text: String) {
        self.ui.banner(text.clone());
        self.flows_edit(|f| f.notice = text.clone());
        if let Ok(rt) = tokio::runtime::Handle::try_current() {
            let me = self.clone();
            rt.spawn(async move {
                tokio::time::sleep(std::time::Duration::from_secs(NOTICE_SECS)).await;
                if me.apps.lock().unwrap().flows.notice == text {
                    me.flows_edit(|f| f.notice.clear());
                }
            });
        }
    }

    /// The rail's Workflows: every flow (a channel the list was opened from is forgotten).
    pub(super) async fn flows_enter_all(self: &Arc<Self>) -> anyhow::Result<()> {
        {
            let f = &mut self.apps.lock().unwrap().flows;
            f.scope = None;
            f.show_all = false;
            f.menu = None;
            f.close_details();
            f.create.close();
        }
        self.flows_enter().await
    }

    /// Channel header › More › Workflows: the screen with the flows that post to this channel.
    /// A channel the team list does not know (no team id yet) opens the whole list.
    pub(super) async fn flows_enter_channel(
        self: &Arc<Self>,
        channel_id: &str,
    ) -> anyhow::Result<()> {
        let Some((group, team_name, channel_name)) = self.channel_flow_scope(channel_id) else {
            return self.flows_enter_all().await;
        };
        let busy = {
            let f = &mut self.apps.lock().unwrap().flows;
            f.scope = Some(Scope {
                group,
                channel: channel_id.to_owned(),
                name: format!("{team_name} › {channel_name}"),
                team_name,
                channel_name,
                ids: None,
                checked: false,
            });
            f.show_all = false;
            f.menu = None;
            f.close_details();
            f.create.close();
            f.loading
        };
        self.ui.open_view("workflows".into());
        if busy {
            // The load that is running asks for the channel's flows when it ends.
            self.flows_push();
            return Ok(());
        }
        self.flows_refresh().await
    }

    /// The filter tabs: `here` (Available in this channel) narrows the list to the channel
    /// again, `all` (Workflows) shows every flow.
    pub(super) async fn flows_scope(self: &Arc<Self>, mode: &str) -> anyhow::Result<()> {
        self.flows_edit(|f| {
            if f.scope.is_some() {
                f.show_all = mode == "all";
                f.menu = None;
                f.keep_open();
            }
        });
        Ok(())
    }

    /// Asks which flows post to the channel the list was opened from (if it was), and keeps the
    /// answer. The service's filter is unverified, so the answer is judged by the flows'
    /// definitions (see `teams_proto::workflows::channel_flow_ids`).
    async fn flows_load_scope(self: &Arc<Self>) {
        let (env, group, channel, all) = {
            let f = &self.apps.lock().unwrap().flows;
            let (Some(s), Some(e)) = (&f.scope, &f.env) else {
                return;
            };
            (
                e.name.clone(),
                s.group.clone(),
                s.channel.clone(),
                f.flows.clone(),
            )
        };
        let (ids, scoped) = match self.src_flows_in_channel(&env, &group, &channel).await {
            Ok(list) => (channel_flow_ids(&all, &list, &group, &channel), list),
            Err(e) => {
                tracing::warn!(err = %e, "the workflows of a channel could not be asked for");
                (None, Vec::new())
            }
        };
        let mut apps = self.apps.lock().unwrap();
        let Flows { scope, flows, .. } = &mut apps.flows;
        let Some(s) = scope.as_mut().filter(|s| s.channel == channel) else {
            return;
        };
        let (keys, m) = match &ids {
            Some(ids) => {
                let (keys, m) = adopt_scope(flows, &scoped, ids);
                (Some(keys), m)
            }
            None => (None, ScopeMatch::default()),
        };
        // by_key > 0: the scoped answer names a listed flow in another form (path or case);
        // by_name > 0: under another id altogether; added > 0: it has a flow the plain list
        // lacks. odd_ids are flow ids only (no link, no `sig`).
        tracing::info!(
            flows = all.len(),
            scoped = scoped.len(),
            in_channel = ids.as_ref().map(Vec::len),
            exact = m.exact,
            by_key = m.by_key,
            by_name = m.by_name,
            added = m.added.len(),
            odd_ids = ?m.odd_ids,
            "channel workflows"
        );
        s.ids = keys;
        s.checked = true;
    }

    pub(super) async fn flows_enter(self: &Arc<Self>) -> anyhow::Result<()> {
        self.ui.open_view("workflows".into());
        let busy = {
            let f = &self.apps.lock().unwrap().flows;
            f.loaded || f.loading
        };
        if busy {
            self.flows_push();
            return Ok(());
        }
        self.flows_refresh().await
    }

    /// Reads the flows again, and the templates of "Create a workflow" when they are not there
    /// yet; neither waits for the other.
    pub(super) async fn flows_refresh(self: &Arc<Self>) -> anyhow::Result<()> {
        let (read, ()) = tokio::join!(self.flows_reload(), self.flows_load_templates());
        read
    }

    async fn flows_reload(self: &Arc<Self>) -> anyhow::Result<()> {
        self.flows_edit(|f| {
            f.loading = true;
            f.status.clear();
        });
        let load = async {
            let env = self
                .src_flow_environments()
                .await?
                .into_iter()
                .max_by_key(|e| e.is_default)
                .ok_or_else(|| anyhow::anyhow!("no Power Automate environment"))?;
            let flows = self.src_flows(&env.name).await?;
            anyhow::Ok((env, flows))
        };
        let result: anyhow::Result<(FlowEnvironment, Vec<Flow>)> =
            super::tasks::limited("Power Automate", super::tasks::LOAD_LIMIT, load).await;
        match &result {
            Ok((_, flows)) => tracing::info!(flows = flows.len(), "flows loaded"),
            Err(e) => tracing::warn!(err = %e, "flows could not be loaded"),
        }
        let ok = {
            let mut a = self.apps.lock().unwrap();
            let f = &mut a.flows;
            f.loaded = true;
            f.loading = false;
            match result {
                Ok((env, flows)) => {
                    f.env = Some(env);
                    f.flows = flows;
                    true
                }
                Err(e) => {
                    f.status = format!("Loading your flows failed: {e}");
                    false
                }
            }
        };
        if ok {
            self.flows_load_scope().await;
            self.apps.lock().unwrap().flows.keep_fresh();
        }
        let open = self.apps.lock().unwrap().flows.keep_open();
        self.flows_push();
        if let Some(id) = open {
            self.flows_select(&id).await?;
        }
        Ok(())
    }

    /// A flow's Details page, with its run history read again.
    pub(super) async fn flows_details(self: &Arc<Self>, id: &str) -> anyhow::Result<()> {
        {
            let f = &mut self.apps.lock().unwrap().flows;
            if !f.flows.iter().any(|x| x.id == id) {
                return Ok(());
            }
            f.menu = None;
            if f.selected.as_deref() != Some(id) {
                f.renaming = false;
                f.rename_error.clear();
            }
            f.details = true;
        }
        self.flows_select(id).await
    }

    /// Back from the Details page to the list.
    pub(super) fn flows_back(self: &Arc<Self>) {
        self.flows_edit(Flows::close_details);
    }

    /// Opens the `…` menu of a listed flow; an empty or unknown id closes it.
    pub(super) fn flows_menu(self: &Arc<Self>, id: &str) {
        self.flows_edit(|f| {
            f.menu = f.flows.iter().any(|x| x.id == id).then(|| id.to_owned());
        });
    }

    /// Reads a flow's run history (for its Details page).
    async fn flows_select(self: &Arc<Self>, id: &str) -> anyhow::Result<()> {
        let env = {
            let mut a = self.apps.lock().unwrap();
            a.flows.selected = Some(id.to_owned());
            a.flows.runs.clear();
            a.flows.runs_loading = true;
            a.flows.env.as_ref().map(|e| e.name.clone())
        };
        self.flows_push();
        let Some(env) = env else { return Ok(()) };
        let runs = self.src_runs(&env, id).await;
        self.flows_edit(|f| {
            // A newer selection may have been made while this one loaded.
            if f.selected.as_deref() != Some(id) {
                return;
            }
            f.runs_loading = false;
            match runs {
                Ok(r) => f.runs = r,
                Err(e) => f.status = format!("Loading the run history failed: {e}"),
            }
        });
        Ok(())
    }
}

impl Engine {
    /// The selected flow and the environment it lives in.
    fn flow_target(&self, id: &str) -> Option<(Flow, String)> {
        let a = self.apps.lock().unwrap();
        let f = a.flows.flows.iter().find(|f| f.id == id)?.clone();
        Some((f, a.flows.env.as_ref()?.name.clone()))
    }

    /// The Details page of this flow is open.
    fn flows_open_on(&self, id: &str) -> bool {
        let f = &self.apps.lock().unwrap().flows;
        f.details && f.selected.as_deref() == Some(id)
    }

    /// Edit (the designer) or Manage (the flow's page) in Power Automate, in the browser.
    pub(super) fn flows_open_portal(self: &Arc<Self>, id: &str, manage: bool) {
        if let Some((_, env)) = self.flow_target(id) {
            self.apps_open_link(&portal_link(&env, id, manage));
        }
    }

    pub(super) fn flows_begin_run(self: &Arc<Self>, id: &str) -> anyhow::Result<()> {
        let Some((f, _)) = self.flow_target(id) else {
            return Ok(());
        };
        let spec = form::confirm(
            format!("Run {}?", f.display_name),
            "The flow starts once now, as you.".into(),
            "Run",
            false,
        );
        self.form_open(Pending::FlowRun(id.to_owned()), spec, String::new());
        Ok(())
    }

    pub(super) fn flows_begin_toggle(self: &Arc<Self>, id: &str) -> anyhow::Result<()> {
        let Some((f, _)) = self.flow_target(id) else {
            return Ok(());
        };
        let (verb, body) = if f.is_on() {
            (
                "Turn off",
                "It stops running on its trigger until you turn it on again.",
            )
        } else {
            ("Turn on", "It starts running on its trigger.")
        };
        let spec = form::confirm(
            format!("{verb} {}?", f.display_name),
            body.into(),
            verb,
            f.is_on(),
        );
        self.form_open(Pending::FlowToggle(id.to_owned()), spec, String::new());
        Ok(())
    }

    pub(super) async fn flows_do_run(self: &Arc<Self>, id: &str) -> Result<(), String> {
        let (f, env) = self
            .flow_target(id)
            .ok_or("This flow is not in the list.")?;
        match self.src_write("run flow", run_request(&env, id)).await {
            Ok(()) => {
                self.ui.banner(format!("Started {}.", f.display_name));
                if self.flows_open_on(id) {
                    let _ = self.flows_select(id).await;
                }
            }
            Err(err) => {
                tracing::warn!(%err, "run flow failed");
                self.ui
                    .banner(format!("Could not run {}: {err}", f.display_name));
            }
        }
        Ok(())
    }

    pub(super) async fn flows_do_toggle(self: &Arc<Self>, id: &str) -> Result<(), String> {
        let (f, env) = self
            .flow_target(id)
            .ok_or("This flow is not in the list.")?;
        let (w, done, failed) = if f.is_on() {
            (
                stop_request(&env, id),
                format!("Turned off {}.", f.display_name),
                format!("Could not turn off {}", f.display_name),
            )
        } else {
            (
                start_request(&env, id),
                format!("Turned on {}.", f.display_name),
                format!("Could not turn on {}", f.display_name),
            )
        };
        match self.src_write("flow state", w).await {
            Ok(()) => {
                self.ui.banner(done);
                // The service decides the state: read the list again.
                self.apps.lock().unwrap().flows.loaded = false;
                let _ = self.flows_refresh().await;
            }
            Err(err) => {
                tracing::warn!(%err, "{failed}");
                self.ui.banner(format!("{failed}: {err}"));
            }
        }
        Ok(())
    }

    pub(super) fn flows_begin_delete(self: &Arc<Self>, id: &str) -> anyhow::Result<()> {
        let Some((f, _)) = self.flow_target(id) else {
            return Ok(());
        };
        let spec = form::confirm(
            format!("Delete {}?", f.display_name),
            "The flow and its run history are deleted. This cannot be undone.".into(),
            "Delete",
            true,
        );
        self.form_open(Pending::FlowDelete(id.to_owned()), spec, String::new());
        Ok(())
    }

    pub(super) async fn flows_do_delete(self: &Arc<Self>, id: &str) -> Result<(), String> {
        let (f, env) = self
            .flow_target(id)
            .ok_or("This flow is not in the list.")?;
        // The answer takes seconds: the dialog goes away and the screen says what is going on.
        self.form_close();
        self.flows_edit(|fl| fl.busy = busy_delete_text(&f.display_name));
        let sent = self
            .src_write("delete flow", delete_request(&env, id))
            .await;
        self.flows_edit(|fl| fl.busy.clear());
        match sent {
            Ok(()) => {
                self.flows_say(format!("Deleted {}.", f.display_name));
                self.flows_edit(|fl| {
                    fl.flows.retain(|x| x.id != id);
                    if let Some(s) = fl.scope.as_mut() {
                        let gone = flow_key(id);
                        s.ids.iter_mut().for_each(|ids| ids.retain(|x| *x != gone));
                    }
                    fl.keep_open();
                });
            }
            Err(err) => {
                tracing::warn!(%err, "delete flow failed");
                self.flows_say(delete_failed_text(&f.display_name));
            }
        }
        Ok(())
    }

    /// Rename on the Details page: the name goes into an edit box, filled with the name.
    pub(super) fn flows_rename_start(self: &Arc<Self>, id: &str) {
        if !self.flows_open_on(id) {
            return;
        }
        self.flows_edit(|f| {
            f.renaming = true;
            f.rename_error.clear();
        });
    }

    /// Esc or Cancel: the edit box closes and the name stays.
    pub(super) fn flows_rename_cancel(self: &Arc<Self>) {
        self.flows_edit(|f| {
            f.renaming = false;
            f.rename_error.clear();
        });
    }

    /// Enter or Save in the edit box. An empty name keeps the box open with a hint; a new name
    /// shows at once and is sent. A refusal brings the old name back and says so in plain words
    /// (the service's answer can be raw JSON, a live 500: it goes to the log only).
    pub(super) async fn flows_rename_save(self: &Arc<Self>, typed: &str) -> anyhow::Result<()> {
        let id = {
            let f = &self.apps.lock().unwrap().flows;
            match (&f.selected, f.details && f.renaming) {
                (Some(id), true) => id.clone(),
                _ => return Ok(()),
            }
        };
        let Some((f, env)) = self.flow_target(&id) else {
            return Ok(());
        };
        let name = match check_rename(&f.display_name, typed) {
            Err(hint) => {
                self.flows_edit(|fl| fl.rename_error = hint.into());
                return Ok(());
            }
            Ok(None) => {
                self.flows_rename_cancel();
                return Ok(());
            }
            Ok(Some(name)) => name,
        };
        let set_name = |fl: &mut Flows, from: &str, to: &str| {
            if let Some(x) = fl
                .flows
                .iter_mut()
                .find(|x| x.id == id && x.display_name == from)
            {
                x.display_name = to.to_owned();
            }
        };
        self.flows_edit(|fl| {
            fl.renaming = false;
            fl.rename_error.clear();
            set_name(fl, &f.display_name, &name);
        });
        match self.src_rename_flow(&env, &id, &name).await {
            Ok(()) => self.flows_say(format!("Renamed to {name}.")),
            Err(err) => {
                tracing::warn!(%err, "rename flow failed");
                self.flows_edit(|fl| set_name(fl, &name, &f.display_name));
                self.flows_say(RENAME_FAILED.into());
            }
        }
        Ok(())
    }

    /// Copies a webhook flow's link to the clipboard. The link is a secret: it is asked for, put
    /// on the clipboard and dropped, never shown, logged or kept.
    pub(super) async fn flows_copy_link(self: &Arc<Self>, id: &str) -> anyhow::Result<()> {
        let Some((f, env)) = self.flow_target(id) else {
            return Ok(());
        };
        if !f.is_webhook() {
            return Ok(());
        }
        let link = match self.src_callback_url(&env, id).await {
            Ok(link) => link,
            Err(err) => {
                tracing::warn!(%err, "webhook link failed");
                self.flows_say(format!(
                    "Could not get the webhook link of {}. Try again later.",
                    f.display_name
                ));
                return Ok(());
            }
        };
        // Offline (demo, tests) nothing is put on the clipboard.
        if !self.apps_offline()
            && let Err(e) = arboard::Clipboard::new().and_then(|mut c| c.set_text(link.expose()))
        {
            tracing::warn!(err = %e, "webhook link could not be copied");
            self.flows_say("The link could not be copied.".into());
            return Ok(());
        }
        self.flows_say(format!(
            "Webhook link of {} copied. Anyone who has it can start the flow.",
            f.display_name
        ));
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use teams_proto::workflows::{parse_flows, parse_runs};

    #[test]
    fn flows_show_state_and_runs_show_status_tone() {
        let now = teams_proto::time::now_ms();
        let f = Flows {
            loaded: true,
            flows: parse_flows(&super::super::fixtures::flows(now)),
            runs: parse_runs(&super::super::fixtures::flow_runs("flow-1", now)),
            selected: Some("flow-1".into()),
            details: true,
            ..Default::default()
        };
        let d = f.data();
        let on: Vec<bool> = d.flows.iter().map(|r| r.on).collect();
        assert_eq!(on, [true, true, false, true, true, false]);
        assert!(d.flows[0].selected && !d.flows[1].selected);
        assert_eq!(
            (d.flows[2].kind.as_str(), d.flows[2].actions),
            ("Manual button", 2)
        );
        assert_eq!(
            (d.flows[1].kind.as_str(), d.flows[1].actions),
            ("Scheduled", 1)
        );
        assert!(
            !d.flows[1].modified.is_empty(),
            "the day it was last changed"
        );
        let tones: Vec<(&str, &str)> = d.runs.iter().map(|r| (r.badge.as_str(), r.tone)).collect();
        assert_eq!(
            tones,
            [("Succeeded", "ok"), ("Failed", "bad"), ("Succeeded", "ok")]
        );
        assert_eq!(d.runs[0].subtitle, "4 s");
        assert!(d.selected_name.starts_with("Post a message"));
        // Only a flow with a button trigger that is on can be run by hand.
        assert!(!d.can_run && d.can_toggle && d.selected_on);
        let mut f = f;
        f.selected = Some("flow-4".into());
        assert!(f.data().can_run);
        f.selected = Some("flow-3".into());
        let d = f.data();
        assert!(
            !d.can_run && d.can_toggle && !d.selected_on,
            "off: turn on, no run"
        );
    }

    fn demo_flows(now: i64) -> Flows {
        Flows {
            loaded: true,
            env: Some(FlowEnvironment {
                name: "Default-demo".into(),
                display_name: "Demo (default)".into(),
                is_default: true,
            }),
            flows: parse_flows(&super::super::fixtures::flows(now)),
            ..Default::default()
        }
    }

    fn labels(v: &[Nav]) -> Vec<&str> {
        v.iter().map(|n| n.label.as_str()).collect()
    }

    #[test]
    fn the_menu_of_a_flow_offers_what_its_kind_and_state_allow() {
        let now = teams_proto::time::now_ms();
        let mut f = demo_flows(now);
        let menu = |f: &Flows, id: &str| {
            let x = f.flows.iter().find(|x| x.id == id).unwrap();
            menu_items(x)
        };
        // A webhook flow that is on: its link, and Turn off.
        assert_eq!(
            labels(&menu(&f, "flow-5")),
            [
                "Edit",
                "Manage",
                "Copy webhook link",
                "Turn off",
                "Details",
                "Delete"
            ]
        );
        // A webhook flow that is off: still its link, and Turn on.
        assert_eq!(
            labels(&menu(&f, "flow-6")),
            [
                "Edit",
                "Manage",
                "Copy webhook link",
                "Turn on",
                "Details",
                "Delete"
            ]
        );
        // A manual flow that is on can be run; one that is off cannot.
        assert_eq!(
            labels(&menu(&f, "flow-4")),
            ["Edit", "Manage", "Run", "Turn off", "Details", "Delete"]
        );
        assert_eq!(
            labels(&menu(&f, "flow-3")),
            ["Edit", "Manage", "Turn on", "Details", "Delete"]
        );
        // Another kind (scheduled): no Run, no link.
        assert_eq!(
            labels(&menu(&f, "flow-2")),
            ["Edit", "Manage", "Turn off", "Details", "Delete"]
        );
        // Suspended by the service: it cannot be turned on or off from here.
        f.flows[1].state = "Suspended".into();
        assert_eq!(
            labels(&menu(&f, "flow-2")),
            ["Edit", "Manage", "Details", "Delete"]
        );
        // Each entry sends the command named by its key.
        let keys: Vec<String> = menu(&f, "flow-5").into_iter().map(|n| n.key).collect();
        assert_eq!(
            keys,
            [
                "flow-edit",
                "flow-manage",
                "flow-copy-link",
                "flow-toggle",
                "flow-details",
                "flow-delete"
            ]
        );
    }

    #[test]
    fn the_open_menu_is_only_for_a_listed_flow() {
        let now = teams_proto::time::now_ms();
        let mut f = demo_flows(now);
        assert!(f.data().menu.is_empty() && f.data().menu_id.is_empty());
        f.menu = Some("flow-4".into());
        let d = f.data();
        assert_eq!(d.menu_id, "flow-4");
        assert_eq!(
            labels(&d.menu),
            ["Edit", "Manage", "Run", "Turn off", "Details", "Delete"]
        );
        // The tab Available in this channel hides flow-4: its menu is not shown.
        scoped_to(&mut f, vec!["flow-5".into(), "flow-6".into()]);
        let d = f.data();
        assert!(d.menu.is_empty() && d.menu_id.is_empty());
    }

    #[test]
    fn edit_and_manage_open_the_flow_in_power_automate() {
        assert_eq!(
            portal_link("Default-demo", "flow-5", false),
            "https://make.powerautomate.com/environments/Default-demo/flows/flow-5/edit"
        );
        assert_eq!(
            portal_link(
                "Default-demo",
                "/providers/Microsoft.ProcessSimple/environments/Default-demo/flows/flow-5",
                true
            ),
            "https://make.powerautomate.com/environments/Default-demo/flows/flow-5/details"
        );
    }

    #[test]
    fn the_details_page_shows_the_flow_its_status_and_how_it_starts() {
        let now = teams_proto::time::now_ms();
        let mut f = demo_flows(now);
        // The list: no flow is open, so no Details content.
        let d = f.data();
        assert!(!d.details);
        assert!(
            d.selected_name.is_empty() && d.how_to_run.is_empty() && d.selected_flow.id.is_empty()
        );
        assert!(!d.can_run && !d.can_toggle && !d.can_copy_link && !d.can_edit);
        // A webhook flow.
        f.selected = Some("flow-5".into());
        f.details = true;
        let d = f.data();
        assert!(d.details);
        assert_eq!(d.selected_name, "Send webhook alerts to Design");
        // The parts of "Webhook · 1 action · Modified <day>", worded by the screen.
        let s = &d.selected_flow;
        assert_eq!((s.kind.as_str(), s.actions, s.on), ("Webhook", 1, true));
        assert!(!s.modified.is_empty());
        assert!(d.selected_on && d.can_toggle && d.can_copy_link && d.can_edit && !d.can_run);
        assert_eq!(d.how_to_run, "webhook");
        // A manual flow: Run, and how it starts.
        f.selected = Some("flow-4".into());
        let d = f.data();
        assert!(d.can_run && !d.can_copy_link);
        assert_eq!(d.how_to_run, "manual");
        // A scheduled one, and a kind with nothing to say.
        f.selected = Some("flow-2".into());
        assert_eq!(f.data().how_to_run, "schedule");
        f.selected = Some("flow-1".into());
        assert_eq!(f.data().how_to_run, "");
        // Back: the list again.
        f.close_details();
        assert!(!f.data().details && f.data().selected_id.is_empty());
    }

    #[test]
    fn a_typed_name_is_checked_before_it_is_sent() {
        let old = "Send my weekly status";
        assert_eq!(check_rename(old, ""), Err("Give the workflow a name."));
        assert_eq!(check_rename(old, "   "), Err("Give the workflow a name."));
        assert_eq!(
            check_rename(old, old),
            Ok(None),
            "unchanged: nothing is sent"
        );
        assert_eq!(check_rename(old, " Send my weekly status "), Ok(None));
        assert_eq!(
            check_rename(old, "  Send my Friday status "),
            Ok(Some("Send my Friday status".to_owned()))
        );
        assert_eq!(
            check_rename(old, &"x".repeat(256)),
            Err("A name can have 255 characters at most.")
        );
        assert!(check_rename(old, &"x".repeat(255)).is_ok());
    }

    #[test]
    fn the_rename_box_and_its_hint_show_only_on_an_open_details_page() {
        let now = teams_proto::time::now_ms();
        let mut f = demo_flows(now);
        f.renaming = true;
        f.rename_error = "Give the workflow a name.".into();
        let d = f.data();
        assert!(!d.renaming && d.rename_error.is_empty(), "no flow is open");
        f.selected = Some("flow-4".into());
        f.details = true;
        let d = f.data();
        assert!(d.renaming);
        assert_eq!(d.rename_error, "Give the workflow a name.");
        // Back to the list closes the box and drops the hint.
        f.close_details();
        assert!(!f.renaming && f.rename_error.is_empty());
    }

    #[test]
    fn a_delete_in_flight_shows_its_busy_text_and_a_notice_shows_until_it_is_cleared() {
        let now = teams_proto::time::now_ms();
        let mut f = Flows {
            loaded: true,
            flows: parse_flows(&super::super::fixtures::flows(now)),
            selected: Some("flow-3".into()),
            ..Default::default()
        };
        let d = f.data();
        assert_eq!((d.busy.as_str(), d.notice.as_str()), ("", ""));
        f.busy = busy_delete_text("Copy a file to OneDrive");
        f.notice = "Webhook link copied.".into();
        let d = f.data();
        assert_eq!(d.busy, "Deleting Copy a file to OneDrive…");
        assert_eq!(d.notice, "Webhook link copied.");
        // The flows stay listed while the request is out.
        assert_eq!(d.flows.len(), 6);
    }

    #[test]
    fn a_failed_delete_says_so_in_plain_words_without_the_answer() {
        assert_eq!(
            delete_failed_text("Copy a file to OneDrive"),
            "Could not delete Copy a file to OneDrive. Try again later."
        );
    }

    #[test]
    fn webhook_triggers_read_as_webhook_and_offer_the_link() {
        for kind in ["TeamsWebhook", "TeamsWebhookV2", "Http"] {
            assert_eq!(trigger_text(Some(kind)), "Webhook", "{kind}");
        }
        assert_eq!(trigger_text(Some("Button")), "Manual button");
        assert_eq!(
            trigger_text(Some("OpenApiConnectionWebhook")),
            "OpenApiConnectionWebhook"
        );
        let now = teams_proto::time::now_ms();
        let mut f = Flows {
            loaded: true,
            flows: parse_flows(&super::super::fixtures::flows(now)),
            selected: Some("flow-5".into()),
            details: true,
            ..Default::default()
        };
        let d = f.data();
        assert_eq!(d.flows[4].kind, "Webhook");
        assert_eq!(d.flows[5].kind, "Webhook");
        assert!(d.can_copy_link, "a webhook flow's link can be copied");
        assert!(!d.can_run, "a webhook flow has no Run button");
        f.selected = Some("flow-4".into());
        assert!(!f.data().can_copy_link, "a button flow has no link");
    }

    #[test]
    fn a_channel_narrows_the_list_and_show_all_brings_the_rest_back() {
        let now = teams_proto::time::now_ms();
        let mut f = Flows {
            loaded: true,
            flows: parse_flows(&super::super::fixtures::flows(now)),
            selected: Some("flow-1".into()),
            details: true,
            scope: Some(Scope {
                group: "g".into(),
                channel: "c".into(),
                name: "Design › Alerts".into(),
                team_name: "Design".into(),
                channel_name: "Alerts".into(),
                ids: Some(vec!["flow-5".into(), "flow-6".into()]),
                checked: true,
            }),
            ..Default::default()
        };
        // A flow open from before that does not post to the channel: back to the list.
        assert_eq!(f.keep_open(), None);
        assert!(!f.details && f.selected.is_none());
        let d = f.data();
        let ids: Vec<&str> = d.flows.iter().map(|r| r.id.as_str()).collect();
        assert_eq!(ids, ["flow-5", "flow-6"]);
        assert_eq!(
            (d.scope_mode.as_str(), d.scope_name.as_str()),
            ("here", "Design › Alerts")
        );
        // Show all: every flow, and a way back.
        f.show_all = true;
        let d = f.data();
        assert_eq!(d.flows.len(), 6);
        assert_eq!(d.scope_mode, "all");
        // A channel with no flow says so, and shows no list.
        f.show_all = false;
        f.scope.as_mut().unwrap().ids = Some(vec![]);
        f.keep_open();
        let d = f.data();
        assert!(d.flows.is_empty());
        assert_eq!(d.status, "No workflow posts to Design › Alerts.");
        assert_eq!(d.scope_mode, "here", "the Workflows tab stays available");
        assert!(d.selected_id.is_empty() && !d.can_toggle && !d.can_copy_link);
        // When the service cannot tell, every flow is listed, with a note and no toggle.
        f.scope.as_mut().unwrap().ids = None;
        f.keep_open();
        let d = f.data();
        assert_eq!(d.flows.len(), 6);
        assert_eq!(d.scope_mode, "");
        assert_eq!(
            d.status,
            "Could not tell which workflows post to Design › Alerts. Showing all of them."
        );
        // No channel at all: nothing changes.
        f.scope = None;
        assert_eq!(f.data().scope_name, "");
    }

    /// The channel's flows as a scoped answer gives them, with `flow-5` and `flow-6` renamed.
    fn scoped_answer(now: i64, five: &str, six: &str) -> Vec<Flow> {
        let mut scoped = parse_flows(&super::super::fixtures::flows_with_definitions(now));
        for f in &mut scoped {
            match f.id.as_str() {
                "flow-5" => f.id = five.into(),
                "flow-6" => f.id = six.into(),
                _ => {}
            }
        }
        scoped
    }

    fn scoped_to(f: &mut Flows, keys: Vec<String>) {
        f.scope = Some(Scope {
            group: super::super::fixtures::FLOW_GROUP.into(),
            channel: super::super::fixtures::FLOW_CHANNEL.into(),
            name: "Design › Alerts".into(),
            team_name: "Design".into(),
            channel_name: "Alerts".into(),
            ids: Some(keys),
            checked: true,
        });
    }

    #[test]
    fn a_channel_flow_named_by_its_path_or_in_another_case_is_listed() {
        use super::super::fixtures::{FLOW_CHANNEL, FLOW_GROUP};
        let now = teams_proto::time::now_ms();
        let mut f = Flows {
            loaded: true,
            flows: parse_flows(&super::super::fixtures::flows(now)),
            ..Default::default()
        };
        let path = "/providers/Microsoft.ProcessSimple/environments/Default-demo/flows/flow-5";
        let scoped = scoped_answer(now, path, "FLOW-6");
        let ids = channel_flow_ids(&f.flows, &scoped, FLOW_GROUP, FLOW_CHANNEL).unwrap();
        assert_eq!(ids, [path, "FLOW-6"]);
        let (keys, m) = adopt_scope(&mut f.flows, &scoped, &ids);
        assert_eq!(
            m,
            ScopeMatch {
                exact: 0,
                by_key: 2,
                by_name: 0,
                added: vec![],
                odd_ids: vec![path.to_owned(), "FLOW-6".to_owned()],
            }
        );
        assert_eq!(f.flows.len(), 6, "nothing added: both are in the list");
        scoped_to(&mut f, keys);
        assert_eq!(f.keep_open(), None, "the list shows, no flow is open");
        let d = f.data();
        let shown: Vec<&str> = d.flows.iter().map(|r| r.id.as_str()).collect();
        assert_eq!(shown, ["flow-5", "flow-6"], "the plain list's ids are kept");
        assert_eq!(d.scope_mode, "here");
        assert!(!d.status.starts_with("No workflow"), "{}", d.status);
    }

    #[test]
    fn a_channel_flow_missing_from_the_plain_list_is_added_to_it() {
        use super::super::fixtures::{FLOW_CHANNEL, FLOW_GROUP};
        let now = teams_proto::time::now_ms();
        let mut f = Flows {
            loaded: true,
            flows: parse_flows(&super::super::fixtures::flows(now)),
            ..Default::default()
        };
        // flow-6 has the same id; flow-5 came back as a flow the plain list does not have.
        let path = "/providers/Microsoft.ProcessSimple/environments/Default-demo/flows/Shared-9";
        let mut scoped = scoped_answer(now, path, "flow-6");
        let shared = scoped.iter_mut().find(|f| f.id == path).unwrap();
        shared.display_name = "Alerts shared with me".into();
        let ids = channel_flow_ids(&f.flows, &scoped, FLOW_GROUP, FLOW_CHANNEL).unwrap();
        let (keys, m) = adopt_scope(&mut f.flows, &scoped, &ids);
        assert_eq!(
            m,
            ScopeMatch {
                exact: 1,
                by_key: 0,
                by_name: 0,
                added: vec!["Shared-9".to_owned()],
                odd_ids: vec![path.to_owned()],
            }
        );
        assert_eq!(f.flows.len(), 7);
        let added = f.flows.last().unwrap();
        assert_eq!(added.id, "Shared-9", "its own requests use the bare name");
        assert_eq!(added.display_name, "Alerts shared with me");
        // Asking again (Refresh keeps the list) adds nothing twice.
        let (keys2, m2) = adopt_scope(&mut f.flows, &scoped, &ids);
        assert_eq!((keys2, f.flows.len()), (keys.clone(), 7));
        assert_eq!((m2.exact, m2.by_key, m2.added.len()), (1, 1, 0));
        scoped_to(&mut f, keys);
        f.keep_open();
        let d = f.data();
        let shown: Vec<&str> = d.flows.iter().map(|r| r.id.as_str()).collect();
        assert_eq!(shown, ["flow-6", "Shared-9"]);
        assert!(!d.status.starts_with("No workflow"), "{}", d.status);
    }

    #[test]
    fn a_channel_flow_under_a_different_id_is_found_by_name_and_creation_time() {
        use super::super::fixtures::{FLOW_CHANNEL, FLOW_GROUP};
        let now = teams_proto::time::now_ms();
        let mut f = Flows {
            loaded: true,
            flows: parse_flows(&super::super::fixtures::flows(now)),
            ..Default::default()
        };
        // Both flows came back under ids that share nothing with the plain list's, and both
        // carry the template's default name: the creation time tells them apart.
        let same = "Send webhook alerts to Design";
        f.flows[5].display_name = same.into();
        let mut scoped = scoped_answer(now, "0f0f0f0f-a", "0f0f0f0f-b");
        scoped.iter_mut().for_each(|s| s.display_name = same.into());
        let ids = channel_flow_ids(&f.flows, &scoped, FLOW_GROUP, FLOW_CHANNEL).unwrap();
        let (keys, m) = adopt_scope(&mut f.flows, &scoped, &ids);
        assert_eq!((m.exact, m.by_key, m.by_name), (0, 0, 2));
        assert!(m.added.is_empty(), "the listed flows are used, not copies");
        assert_eq!(f.flows.len(), 6);
        scoped_to(&mut f, keys);
        f.keep_open();
        let shown: Vec<String> = f.data().flows.into_iter().map(|r| r.id).collect();
        assert_eq!(shown, ["flow-5", "flow-6"]);
    }

    #[test]
    fn a_channel_flow_is_found_by_another_id_its_answer_gives() {
        use super::super::fixtures::{FLOW_CHANNEL, FLOW_GROUP, flows, flows_with_definitions};
        let now = teams_proto::time::now_ms();
        let mut f = Flows {
            loaded: true,
            flows: parse_flows(&flows(now)),
            ..Default::default()
        };
        // The filtered answer names flow-5 by another id and gives its resource path too.
        let mut v = flows_with_definitions(now);
        let five = v["value"]
            .as_array_mut()
            .unwrap()
            .iter_mut()
            .find(|x| x["name"] == "flow-5")
            .unwrap();
        five["name"] = "WF-ENTITY-5".into();
        five["id"] =
            "/providers/Microsoft.ProcessSimple/environments/Default-demo/flows/FLOW-5".into();
        let scoped = parse_flows(&v);
        let ids = channel_flow_ids(&f.flows, &scoped, FLOW_GROUP, FLOW_CHANNEL).unwrap();
        assert_eq!(ids, ["WF-ENTITY-5", "flow-6"]);
        let (keys, m) = adopt_scope(&mut f.flows, &scoped, &ids);
        assert_eq!((m.exact, m.by_key, m.by_name), (1, 1, 0));
        assert_eq!(m.odd_ids, ["WF-ENTITY-5"]);
        scoped_to(&mut f, keys);
        f.keep_open();
        let shown: Vec<String> = f.data().flows.into_iter().map(|r| r.id).collect();
        assert_eq!(shown, ["flow-5", "flow-6"]);
    }

    #[test]
    fn no_workflow_posts_here_only_for_an_empty_scoped_answer() {
        let now = teams_proto::time::now_ms();
        let mut f = Flows {
            loaded: true,
            flows: parse_flows(&super::super::fixtures::flows(now)),
            ..Default::default()
        };
        // Flows were named but none of them can be shown: not "no workflow posts here".
        scoped_to(&mut f, vec!["gone-1".into()]);
        f.keep_open();
        let d = f.data();
        assert!(d.flows.is_empty());
        assert_eq!(
            d.status,
            "Could not show the workflows that post to Design › Alerts. The Workflows tab lists all of them."
        );
        assert_eq!(d.scope_mode, "here", "the Workflows tab stays available");
        scoped_to(&mut f, vec![]);
        assert_eq!(f.data().status, "No workflow posts to Design › Alerts.");
    }

    #[test]
    fn a_new_flow_stays_listed_under_its_channel_until_the_service_lists_it() {
        let now = teams_proto::time::now_ms();
        let mut f = demo_flows(now);
        scoped_to(&mut f, vec!["flow-5".into(), "flow-6".into()]);
        let mut new = f.flows[4].clone();
        new.id = "flow-new-1".into();
        new.display_name = "Send webhook alerts to Alerts".into();
        new.aliases.clear();
        let (group, channel) = (
            super::super::fixtures::FLOW_GROUP.to_owned(),
            super::super::fixtures::FLOW_CHANNEL.to_owned(),
        );
        f.selected = Some(new.id.clone());
        f.details = true;
        f.created = Some(new.id.clone());
        f.fresh = Some((new.clone(), group.clone(), channel.clone()));
        f.keep_fresh();
        // Not listed yet: kept in the list, under this channel, open and marked as just made.
        let d = f.data();
        let ids: Vec<&str> = d.flows.iter().map(|r| r.id.as_str()).collect();
        assert_eq!(ids, ["flow-5", "flow-6", "flow-new-1"]);
        assert!(d.details && d.created && d.can_copy_link);
        assert_eq!(d.selected_name, "Send webhook alerts to Alerts");
        // A reload that still lacks it keeps it once.
        f.flows.retain(|x| x.id != "flow-new-1");
        f.keep_fresh();
        f.keep_fresh();
        assert_eq!(
            f.flows.iter().filter(|x| x.key() == "flow-new-1").count(),
            1
        );
        // The service lists it, under its resource path in another case: that one is open now,
        // with no copy.
        f.flows.retain(|x| x.id != "flow-new-1");
        let mut listed = new.clone();
        listed.state = "Started".into();
        listed.modified_ms = Some(now);
        listed.id =
            "/providers/Microsoft.ProcessSimple/environments/Default-demo/flows/FLOW-NEW-1".into();
        f.flows.push(listed.clone());
        f.keep_fresh();
        assert!(f.fresh.is_none());
        assert_eq!(f.selected.as_deref(), Some(listed.id.as_str()));
        assert!(f.data().created);
        assert_eq!(f.flows.len(), 7);
        // Leaving the Details page ends "just created".
        f.close_details();
        assert!(f.created.is_none());
    }
}
