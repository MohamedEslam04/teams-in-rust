//! Workflows (Power Automate): your flows and a flow's run history, with Run (a manual flow),
//! Turn on or off, Rename, Delete and Copy webhook link (a webhook flow), and the list narrowed to
//! one channel's flows (channel header › More › Workflows). The write requests are UNVERIFIED
//! against a real account (see `teams_proto::workflows`), so a refusal is shown as it came.
//!
//! A webhook link is a secret (its `sig` is the whole protection): it goes from the answer to the
//! clipboard and nowhere else. It is never put in a banner, a dialog, the log or the state.

use super::form::{self, Pending};
use super::view::{FlowsData, Row, day, duration, moment};
use crate::backend::Engine;
use std::sync::Arc;
use teams_proto::workflows::{
    Flow, FlowEnvironment, FlowRun, channel_flow_ids, delete_request, flow_key, flow_name,
    rename_request, run_request, start_request, stop_request,
};

/// The channel the list was opened from.
#[derive(Default)]
struct Scope {
    group: String,
    channel: String,
    /// `Team › Channel`.
    name: String,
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
}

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

    /// Keeps the selection on a flow of the list, else the first one. Returns the selection.
    fn fix_selection(&mut self) -> Option<String> {
        let keep = {
            let v = self.visible();
            self.selected
                .as_ref()
                .filter(|s| v.iter().any(|f| f.id == **s))
                .cloned()
                .or_else(|| v.first().map(|f| f.id.clone()))
        };
        self.selected = keep.clone();
        keep
    }

    pub fn data(&self) -> FlowsData {
        let visible = self.visible();
        let flows = visible
            .iter()
            .map(|f| Row {
                id: f.id.clone(),
                title: f.display_name.clone(),
                subtitle: format!(
                    "{} · {} action{}",
                    trigger_text(f.trigger.as_deref()),
                    f.action_count,
                    if f.action_count == 1 { "" } else { "s" }
                ),
                meta: f
                    .modified_ms
                    .map(|m| format!("Modified {}", day(m)))
                    .unwrap_or_default(),
                badge: if f.is_on() { "On".into() } else { "Off".into() },
                tone: if f.is_on() { "ok" } else { "" },
                selected: self.selected.as_deref() == Some(f.id.as_str()),
                ..Default::default()
            })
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
            .find(|f| self.selected.as_deref() == Some(f.id.as_str()));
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
                    "Could not show the workflows that post to {name}. Show all workflows to see them."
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
            can_toggle: selected.is_some_and(|f| matches!(f.state.as_str(), "Started" | "Stopped")),
            selected_on: selected.is_some_and(|f| f.is_on()),
            can_copy_link: selected.is_some_and(|f| f.is_webhook()),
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
        }
        self.flows_enter().await
    }

    /// Channel header › More › Workflows: the screen with the flows that post to this channel.
    /// A channel the team list does not know (no team id yet) opens the whole list.
    pub(super) async fn flows_enter_channel(
        self: &Arc<Self>,
        channel_id: &str,
    ) -> anyhow::Result<()> {
        let Some((group, name)) = self.channel_flow_scope(channel_id) else {
            return self.flows_enter_all().await;
        };
        let busy = {
            let f = &mut self.apps.lock().unwrap().flows;
            f.scope = Some(Scope {
                group,
                channel: channel_id.to_owned(),
                name,
                ids: None,
                checked: false,
            });
            f.show_all = false;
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

    /// `here` narrows the list to the channel again, `all` shows every flow.
    pub(super) async fn flows_scope(self: &Arc<Self>, mode: &str) -> anyhow::Result<()> {
        let first = {
            let f = &mut self.apps.lock().unwrap().flows;
            if f.scope.is_none() {
                return Ok(());
            }
            f.show_all = mode == "all";
            f.fix_selection()
        };
        self.flows_push();
        match first {
            Some(id) => self.flows_select(&id).await,
            None => Ok(()),
        }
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

    pub(super) async fn flows_refresh(self: &Arc<Self>) -> anyhow::Result<()> {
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
        }
        let first = self.apps.lock().unwrap().flows.fix_selection();
        self.flows_push();
        if let Some(id) = first {
            self.flows_select(&id).await?;
        }
        Ok(())
    }

    /// Shows a flow's run history.
    pub(super) async fn flows_select(self: &Arc<Self>, id: &str) -> anyhow::Result<()> {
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
                let _ = self.flows_select(id).await;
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

    pub(super) fn flows_begin_rename(self: &Arc<Self>, id: &str) -> anyhow::Result<()> {
        let Some((f, _)) = self.flow_target(id) else {
            return Ok(());
        };
        let mut spec = form::confirm("Rename the flow".into(), String::new(), "Rename", false);
        spec.fields = vec![("Name".into(), f.display_name)];
        spec.kinds = vec!["text".into()];
        self.form_open(Pending::FlowRename(id.to_owned()), spec, String::new());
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
                let first = {
                    let fl = &mut self.apps.lock().unwrap().flows;
                    fl.flows.retain(|x| x.id != id);
                    if let Some(s) = fl.scope.as_mut() {
                        let gone = flow_key(id);
                        s.ids.iter_mut().for_each(|ids| ids.retain(|x| *x != gone));
                    }
                    fl.runs.clear();
                    fl.fix_selection()
                };
                self.flows_push();
                if let Some(next) = first {
                    let _ = self.flows_select(&next).await;
                }
            }
            Err(err) => {
                tracing::warn!(%err, "delete flow failed");
                self.flows_say(delete_failed_text(&f.display_name));
            }
        }
        Ok(())
    }

    pub(super) async fn flows_do_rename(
        self: &Arc<Self>,
        id: &str,
        fields: &[String],
    ) -> Result<(), String> {
        let (f, env) = self
            .flow_target(id)
            .ok_or("This flow is not in the list.")?;
        let name = form::field(fields, 0);
        if name.is_empty() {
            return Err("The name cannot be empty.".into());
        }
        if name.chars().count() > 255 {
            return Err("The name can have 255 characters at most.".into());
        }
        if name == f.display_name {
            return Ok(());
        }
        match self
            .src_write("rename flow", rename_request(&env, id, &name))
            .await
        {
            Ok(()) => {
                self.flows_say(format!("Renamed to {name}."));
                self.flows_edit(|fl| {
                    if let Some(x) = fl.flows.iter_mut().find(|x| x.id == id) {
                        x.display_name = name;
                    }
                });
            }
            Err(err) => {
                // The service's answer can be raw JSON (a live 500 `ArgumentNullException`):
                // it goes to the log, the banner stays plain.
                tracing::warn!(%err, "rename flow failed");
                self.flows_say("Could not rename the workflow. Try again later.".into());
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
            ..Default::default()
        };
        let d = f.data();
        let badges: Vec<&str> = d.flows.iter().map(|r| r.badge.as_str()).collect();
        assert_eq!(badges, ["On", "On", "Off", "On", "On", "Off"]);
        assert!(d.flows[0].selected && !d.flows[1].selected);
        assert_eq!(d.flows[2].subtitle, "Manual button · 2 actions");
        assert_eq!(d.flows[1].subtitle, "Scheduled · 1 action");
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
            ..Default::default()
        };
        let d = f.data();
        assert_eq!(d.flows[4].subtitle, "Webhook · 1 action");
        assert_eq!(d.flows[5].subtitle, "Webhook · 1 action");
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
            scope: Some(Scope {
                group: "g".into(),
                channel: "c".into(),
                name: "Design › Alerts".into(),
                ids: Some(vec!["flow-5".into(), "flow-6".into()]),
                checked: true,
            }),
            ..Default::default()
        };
        // The selection moves to a flow of the channel.
        assert_eq!(f.fix_selection().as_deref(), Some("flow-5"));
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
        f.fix_selection();
        let d = f.data();
        assert!(d.flows.is_empty());
        assert_eq!(d.status, "No workflow posts to Design › Alerts.");
        assert_eq!(d.scope_mode, "here", "Show all stays available");
        assert!(d.selected_id.is_empty() && !d.can_toggle && !d.can_copy_link);
        // When the service cannot tell, every flow is listed, with a note and no toggle.
        f.scope.as_mut().unwrap().ids = None;
        f.fix_selection();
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
        assert_eq!(f.fix_selection().as_deref(), Some("flow-5"));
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
        f.fix_selection();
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
        f.fix_selection();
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
        f.fix_selection();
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
        f.fix_selection();
        let d = f.data();
        assert!(d.flows.is_empty());
        assert_eq!(
            d.status,
            "Could not show the workflows that post to Design › Alerts. Show all workflows to see them."
        );
        assert_eq!(d.scope_mode, "here", "Show all stays available");
        scoped_to(&mut f, vec![]);
        assert_eq!(f.data().status, "No workflow posts to Design › Alerts.");
    }
}
