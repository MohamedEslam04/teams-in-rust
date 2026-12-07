//! "Create a workflow", as Teams web's channel › Workflows dialog has it: a row of template cards
//! (the webhook search, `Client::webhook_templates`, read in the background) and "Build from
//! scratch". A template that needs only Microsoft Teams (`FlowTemplate::teams_only`) opens the
//! in-app create form; any other card, and "Build from scratch", opens Power Automate in the
//! browser.
//!
//! The form: the template's title and description, the name (prefilled as Teams does, "Send
//! webhook alerts to <channel>", and checked before it is sent), and the team and channel. From a
//! channel they are that channel's, shown and not picked; from the app bar they are picked from
//! the app's own team list. Save creates the flow (`Client::create_webhook_flow`) and opens its
//! Details page, which says the webhook is ready and offers Copy webhook link first. A refusal is
//! shown in plain words, with a button to Power Automate when that is where it can be fixed.

use super::{PORTAL, check_name};
use crate::backend::Engine;
use crate::backend::appstore::view::{FlowCreateData, FlowTemplateRow, Nav};
use std::sync::Arc;
use teams_proto::workflows::{
    CreateFlowError, FlowTemplate, WEBHOOK_TEMPLATE_ID, default_display_name,
    open_in_power_automate_url,
};

/// The most template cards shown.
const MAX_CARDS: usize = 6;

/// What a refused or unanswered create says (the answer goes to the log only).
const CREATE_FAILED: &str = "Could not create the workflow. Try again later.";

/// What Save says without a team and a channel.
const PICK_HINT: &str = "Pick a team and a channel.";

/// The card text of the known webhook template when the search does not give one (Teams web's).
const WEBHOOK_DESCRIPTION: &str =
    "Get updates in Teams from tools like GitHub, Zapier, or any apps compatible with webhook";

/// Power Automate's page for a new flow from nothing.
fn scratch_link(env: &str) -> String {
    format!("{PORTAL}/{env}/create")
}

/// Power Automate's connections page, where Microsoft Teams is connected or signed in again.
fn connections_link(env: &str) -> String {
    format!("{PORTAL}/{env}/connections")
}

fn card_description(t: &FlowTemplate) -> String {
    if t.description.is_empty() && t.id == WEBHOOK_TEMPLATE_ID {
        WEBHOOK_DESCRIPTION.into()
    } else {
        t.description.clone()
    }
}

/// The plain words of a failed create, and the button they offer (see
/// `FlowCreateData::error_action`). The service's own answer is never shown.
fn error_text(e: &CreateFlowError) -> (String, &'static str) {
    match e {
        CreateFlowError::NoTeamsConnection | CreateFlowError::TeamsConnectionNotReady => {
            (e.to_string(), "connection")
        }
        CreateFlowError::NeedsOtherInputs | CreateFlowError::NoDefinition => {
            (e.to_string(), "template")
        }
        CreateFlowError::NoEnvironmentHost => (e.to_string(), ""),
        CreateFlowError::Api(_) => (CREATE_FAILED.into(), ""),
    }
}

/// A team a new flow can post to, with its channels (id, name).
#[derive(Clone, Debug, PartialEq)]
struct PickTeam {
    group: String,
    name: String,
    channels: Vec<(String, String)>,
}

/// The templates and the open create form.
#[derive(Default)]
pub(super) struct Create {
    templates: Vec<FlowTemplate>,
    loading: bool,
    loaded: bool,
    failed: bool,
    form: Option<Form>,
}

/// The create form.
struct Form {
    template: FlowTemplate,
    /// The team and channel are the channel's the screen was opened from.
    fixed: bool,
    teams: Vec<PickTeam>,
    /// The picked team's group id and channel id.
    team: Option<String>,
    channel: Option<String>,
    /// The name the box starts from: the default name of the picked channel, until the user
    /// types in the box.
    prefill: String,
    touched: bool,
    name_error: String,
    pick_error: String,
    saving: bool,
    error: String,
    error_action: &'static str,
}

impl Form {
    /// A form for `template` posting to one of `teams`. A single team (always the case from a
    /// channel) is picked at once, and so is a team's single channel.
    fn new(template: FlowTemplate, teams: Vec<PickTeam>, fixed: bool) -> Form {
        let mut f = Form {
            template,
            fixed,
            teams,
            team: None,
            channel: None,
            prefill: String::new(),
            touched: false,
            name_error: String::new(),
            pick_error: String::new(),
            saving: false,
            error: String::new(),
            error_action: "",
        };
        let only = (f.teams.len() == 1).then(|| f.teams[0].group.clone());
        match only {
            Some(group) => f.pick_team(&group),
            None => f.refill(),
        }
        f
    }

    fn picked_team(&self) -> Option<&PickTeam> {
        let group = self.team.as_deref()?;
        self.teams.iter().find(|t| t.group == group)
    }

    fn channel_name(&self) -> Option<&str> {
        let id = self.channel.as_deref()?;
        self.picked_team()?
            .channels
            .iter()
            .find(|(c, _)| c == id)
            .map(|(_, n)| n.as_str())
    }

    /// The name box follows the picked channel until the user types in it.
    fn refill(&mut self) {
        if !self.touched {
            self.prefill = default_display_name(self.channel_name().unwrap_or_default());
        }
    }

    fn clear_error(&mut self) {
        self.error.clear();
        self.error_action = "";
    }

    fn pick_team(&mut self, group: &str) {
        let Some(t) = self.teams.iter().find(|t| t.group == group) else {
            return;
        };
        self.channel = match t.channels.as_slice() {
            [(only, _)] => Some(only.clone()),
            _ => None,
        };
        self.team = Some(group.to_owned());
        self.pick_error.clear();
        self.clear_error();
        self.refill();
    }

    fn pick_channel(&mut self, id: &str) {
        if !self
            .picked_team()
            .is_some_and(|t| t.channels.iter().any(|(c, _)| c == id))
        {
            return;
        }
        self.channel = Some(id.to_owned());
        self.pick_error.clear();
        self.clear_error();
        self.refill();
    }

    /// The user typed in the name box. True when the screen has to change (the hint goes, or
    /// the box stops following the channel).
    fn typed(&mut self) -> bool {
        let changed = !self.touched || !self.name_error.is_empty();
        self.touched = true;
        self.name_error.clear();
        changed
    }

    /// The group id, channel id and name to create with; `None` with the hints set when one is
    /// missing.
    fn check(&mut self, typed: &str) -> Option<(String, String, String)> {
        self.name_error.clear();
        self.pick_error.clear();
        self.clear_error();
        let name = match check_name(typed) {
            Ok(n) => Some(n),
            Err(hint) => {
                self.name_error = hint.into();
                None
            }
        };
        let place = match (&self.team, &self.channel) {
            (Some(g), Some(c)) => Some((g.clone(), c.clone())),
            _ => {
                self.pick_error = PICK_HINT.into();
                None
            }
        };
        let ((group, channel), name) = (place?, name?);
        Some((group, channel, name))
    }

    fn failed(&mut self, e: &CreateFlowError) {
        self.saving = false;
        (self.error, self.error_action) = error_text(e);
    }
}

impl Create {
    pub(super) fn close(&mut self) {
        self.form = None;
    }

    /// The cards: the templates the app builds first, at most [`MAX_CARDS`].
    fn cards(&self) -> Vec<FlowTemplateRow> {
        let mut v: Vec<&FlowTemplate> = self.templates.iter().collect();
        v.sort_by_key(|t| !t.teams_only());
        v.into_iter()
            .take(MAX_CARDS)
            .map(|t| FlowTemplateRow {
                id: t.id.clone(),
                title: t.title.clone(),
                description: card_description(t),
                native: t.teams_only(),
            })
            .collect()
    }

    /// `env_known`: the Power Automate environment is read (the cards need it);
    /// `flows_loading`: the flows (and so the environment) are being read.
    pub(super) fn data(&self, env_known: bool, flows_loading: bool) -> FlowCreateData {
        let templates_state = if self.loading || (!env_known && flows_loading) {
            "loading"
        } else if self.failed || !env_known {
            "failed"
        } else {
            ""
        };
        let mut d = FlowCreateData {
            templates: if templates_state.is_empty() {
                self.cards()
            } else {
                Vec::new()
            },
            templates_state,
            scratch: env_known,
            ..Default::default()
        };
        if let Some(f) = &self.form {
            let team = f.picked_team();
            d.open = true;
            d.title = f.template.title.clone();
            d.description = card_description(&f.template);
            d.name = f.prefill.clone();
            d.name_error = f.name_error.clone();
            d.fixed = f.fixed;
            d.team = team.map(|t| t.name.clone()).unwrap_or_default();
            d.channel = f.channel_name().unwrap_or_default().to_owned();
            d.team_id = f.team.clone().unwrap_or_default();
            d.channel_id = f.channel.clone().unwrap_or_default();
            d.teams = f
                .teams
                .iter()
                .map(|t| Nav::new(&t.group, &t.name))
                .collect();
            d.channels = team
                .map(|t| {
                    t.channels
                        .iter()
                        .map(|(id, name)| Nav::new(id, name))
                        .collect()
                })
                .unwrap_or_default();
            d.pick_error = f.pick_error.clone();
            d.saving = f.saving;
            d.error = f.error.clone();
            d.error_action = f.error_action;
        }
        d
    }
}

impl Engine {
    /// Reads the templates of "Create a workflow" unless they are there or being read; a failed
    /// read is tried again on the next refresh.
    pub(super) async fn flows_load_templates(self: &Arc<Self>) {
        {
            let c = &mut self.apps.lock().unwrap().flows.create;
            if c.loading || (c.loaded && !c.failed) {
                return;
            }
            c.loading = true;
        }
        self.flows_push();
        let read = self.src_flow_templates().await;
        match &read {
            Ok(t) => tracing::info!(templates = t.len(), "workflow templates loaded"),
            Err(e) => tracing::warn!(err = %e, "workflow templates could not be loaded"),
        }
        self.flows_edit(|f| {
            let c = &mut f.create;
            c.loading = false;
            c.loaded = true;
            match read {
                Ok(t) => {
                    c.templates = t;
                    c.failed = false;
                }
                Err(_) => c.failed = true,
            }
        });
    }

    /// A template card: a template the app builds opens the create form, prefilled from the
    /// channel the screen was opened from (else with the Team and Channel pickers); any other
    /// opens Power Automate in the browser.
    pub(crate) fn flows_create_start(self: &Arc<Self>, template_id: &str) {
        let (template, env, here) = {
            let f = &self.apps.lock().unwrap().flows;
            let Some(t) = f.create.templates.iter().find(|t| t.id == template_id) else {
                return;
            };
            let here = f.scope.as_ref().map(|s| PickTeam {
                group: s.group.clone(),
                name: s.team_name.clone(),
                channels: vec![(s.channel.clone(), s.channel_name.clone())],
            });
            (t.clone(), f.env.as_ref().map(|e| e.name.clone()), here)
        };
        if !template.teams_only() {
            if let Some(env) = env {
                self.apps_open_link(&open_in_power_automate_url(&template.id, &env));
            }
            return;
        }
        let (teams, fixed) = match here {
            Some(t) => (vec![t], true),
            None => (
                self.flow_teams()
                    .into_iter()
                    .map(|(group, name, channels)| PickTeam {
                        group,
                        name,
                        channels,
                    })
                    .collect(),
                false,
            ),
        };
        self.flows_edit(|f| {
            f.menu = None;
            f.close_details();
            f.create.form = Some(Form::new(template, teams, fixed));
        });
    }

    /// "Build from scratch": Power Automate's new flow page, in the browser.
    pub(crate) fn flows_create_scratch(self: &Arc<Self>) {
        let env = self
            .apps
            .lock()
            .unwrap()
            .flows
            .env
            .as_ref()
            .map(|e| e.name.clone());
        if let Some(env) = env {
            self.apps_open_link(&scratch_link(&env));
        }
    }

    /// Back from the create form to the list; nothing is kept.
    pub(crate) fn flows_create_back(self: &Arc<Self>) {
        self.flows_edit(|f| f.create.close());
    }

    pub(crate) fn flows_create_team(self: &Arc<Self>, group: &str) {
        self.flows_edit(|f| {
            if let Some(form) = f.create.form.as_mut() {
                form.pick_team(group);
            }
        });
    }

    pub(crate) fn flows_create_channel(self: &Arc<Self>, id: &str) {
        self.flows_edit(|f| {
            if let Some(form) = f.create.form.as_mut() {
                form.pick_channel(id);
            }
        });
    }

    /// A key typed in the name box: the hint goes and the name stops following the channel.
    pub(crate) fn flows_create_typed(self: &Arc<Self>) {
        let changed = self
            .apps
            .lock()
            .unwrap()
            .flows
            .create
            .form
            .as_mut()
            .is_some_and(Form::typed);
        if changed {
            self.flows_push();
        }
    }

    /// The button a refusal offers: Power Automate's connections (to connect Microsoft Teams) or
    /// the template in Power Automate.
    pub(crate) fn flows_create_help(self: &Arc<Self>) {
        let link = {
            let f = &self.apps.lock().unwrap().flows;
            let (Some(env), Some(form)) = (f.env.as_ref(), f.create.form.as_ref()) else {
                return;
            };
            match form.error_action {
                "connection" => connections_link(&env.name),
                "template" => open_in_power_automate_url(&form.template.id, &env.name),
                _ => return,
            }
        };
        self.apps_open_link(&link);
    }

    /// Save: checks the name, the team and the channel, then creates the flow. On success its
    /// Details page opens, saying the webhook is ready, and the list is read again; on a refusal
    /// the form stays with the reason in plain words.
    pub(crate) async fn flows_create_save(self: &Arc<Self>, typed: &str) -> anyhow::Result<()> {
        let job = {
            let fl = &mut self.apps.lock().unwrap().flows;
            let env = fl.env.as_ref().map(|e| e.name.clone());
            let Some(form) = fl.create.form.as_mut().filter(|f| !f.saving) else {
                return Ok(());
            };
            match (form.check(typed), env) {
                (Some((group, channel, name)), Some(env)) => {
                    form.saving = true;
                    Some((form.template.id.clone(), group, channel, name, env))
                }
                (Some(_), None) => {
                    form.error = CREATE_FAILED.into();
                    None
                }
                (None, _) => None,
            }
        };
        self.flows_push();
        let Some((template, group, channel, name, env)) = job else {
            return Ok(());
        };
        match self
            .src_create_flow(&env, &template, &group, &channel, &name)
            .await
        {
            Ok(flow) => {
                tracing::info!(template = %template, "workflow created");
                let id = flow.id.clone();
                self.flows_edit(|f| {
                    f.create.close();
                    f.menu = None;
                    f.close_details();
                    f.selected = Some(id.clone());
                    f.details = true;
                    f.created = Some(id.clone());
                    f.fresh = Some((flow, group, channel));
                    f.keep_fresh();
                });
                // The service decides what is listed: read the list again (the new flow stays
                // until it is there).
                self.flows_refresh().await?;
            }
            Err(e) => {
                tracing::warn!(err = %e, "workflow could not be created");
                self.flows_edit(|f| {
                    if let Some(form) = f.create.form.as_mut() {
                        form.failed(&e);
                    }
                });
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn template(id: &str, connectors: &[&str]) -> FlowTemplate {
        FlowTemplate {
            id: id.into(),
            title: format!("Template {id}"),
            description: String::new(),
            connectors: connectors.iter().map(|c| (*c).to_owned()).collect(),
        }
    }

    fn team(group: &str, name: &str, channels: &[(&str, &str)]) -> PickTeam {
        PickTeam {
            group: group.into(),
            name: name.into(),
            channels: channels
                .iter()
                .map(|(i, n)| ((*i).to_owned(), (*n).to_owned()))
                .collect(),
        }
    }

    fn webhook() -> FlowTemplate {
        template(WEBHOOK_TEMPLATE_ID, &[])
    }

    #[test]
    fn from_a_channel_the_form_is_prefilled_and_saves_at_once() {
        let here = || vec![team("g-1", "Design", &[("19:c1", "Alerts")])];
        let mut c = Create::default();
        assert!(!c.data(true, false).open);
        c.form = Some(Form::new(webhook(), here(), true));
        let d = c.data(true, false);
        assert!(d.open && d.fixed);
        assert_eq!(d.title, format!("Template {WEBHOOK_TEMPLATE_ID}"));
        assert_eq!(d.name, "Send webhook alerts to Alerts");
        assert_eq!((d.team.as_str(), d.channel.as_str()), ("Design", "Alerts"));
        assert_eq!(d.description, WEBHOOK_DESCRIPTION);
        assert!(!d.saving && d.error.is_empty());
        let mut f = Form::new(webhook(), here(), true);
        assert_eq!(
            f.check("  Send webhook alerts to Alerts "),
            Some((
                "g-1".into(),
                "19:c1".into(),
                "Send webhook alerts to Alerts".into()
            ))
        );
        assert!(f.name_error.is_empty() && f.pick_error.is_empty());
    }

    #[test]
    fn an_empty_name_is_blocked_with_a_hint() {
        let mut f = Form::new(
            webhook(),
            vec![team("g-1", "Design", &[("19:c1", "Alerts")])],
            true,
        );
        assert_eq!(f.check("   "), None);
        assert_eq!(f.name_error, "Give the workflow a name.");
        assert_eq!(f.check(&"x".repeat(256)), None);
        assert_eq!(f.name_error, "A name can have 255 characters at most.");
        // Typing clears the hint.
        assert!(f.typed());
        assert!(f.name_error.is_empty());
        assert!(!f.typed(), "nothing more changes on the next key");
    }

    #[test]
    fn without_a_channel_the_team_then_the_channel_are_picked() {
        let teams = vec![
            team(
                "g-1",
                "Design",
                &[("19:c1", "Alerts"), ("19:c2", "General")],
            ),
            team("g-2", "Ops", &[("19:c3", "Pager")]),
        ];
        let mut f = Form::new(webhook(), teams, false);
        assert!(!f.fixed && f.team.is_none() && f.channel.is_none());
        assert_eq!(f.prefill, "Send webhook alerts to a channel");
        // Save without a place: a hint, nothing sent.
        assert_eq!(f.check("Alerts"), None);
        assert_eq!(f.pick_error, "Pick a team and a channel.");
        // A team with several channels: the channel is still to pick.
        f.pick_team("g-1");
        assert!(f.pick_error.is_empty());
        assert_eq!(f.check("Alerts"), None);
        f.pick_channel("19:c2");
        assert_eq!(f.prefill, "Send webhook alerts to General");
        // A channel of another team is not taken.
        f.pick_channel("19:c3");
        assert_eq!(f.channel.as_deref(), Some("19:c2"));
        // A team with one channel picks it.
        f.pick_team("g-2");
        assert_eq!(f.channel.as_deref(), Some("19:c3"));
        assert_eq!(f.prefill, "Send webhook alerts to Pager");
        // Once the user typed a name, a new channel leaves it alone.
        f.typed();
        f.pick_team("g-1");
        f.pick_channel("19:c1");
        assert_eq!(f.prefill, "Send webhook alerts to Pager");
        assert_eq!(
            f.check("My alerts"),
            Some(("g-1".into(), "19:c1".into(), "My alerts".into()))
        );
        // An unknown team changes nothing.
        f.pick_team("g-9");
        assert_eq!(f.team.as_deref(), Some("g-1"));

        let mut c = Create {
            form: Some(f),
            ..Default::default()
        };
        let d = c.data(true, false);
        let keys = |v: &[Nav]| v.iter().map(|n| n.key.clone()).collect::<Vec<_>>();
        assert_eq!(keys(&d.teams), ["g-1", "g-2"]);
        assert_eq!(keys(&d.channels), ["19:c1", "19:c2"]);
        assert_eq!(
            (d.team_id.as_str(), d.channel_id.as_str()),
            ("g-1", "19:c1")
        );
        c.close();
        assert!(!c.data(true, false).open);
    }

    #[test]
    fn a_refusal_shows_plain_words_and_the_way_out() {
        let mut f = Form::new(
            webhook(),
            vec![team("g-1", "Design", &[("19:c1", "Alerts")])],
            true,
        );
        f.saving = true;
        f.failed(&CreateFlowError::NoTeamsConnection);
        assert!(!f.saving);
        assert_eq!(f.error, CreateFlowError::NoTeamsConnection.to_string());
        assert_eq!(f.error_action, "connection");
        f.failed(&CreateFlowError::TeamsConnectionNotReady);
        assert_eq!(f.error_action, "connection");
        f.failed(&CreateFlowError::NeedsOtherInputs);
        assert_eq!(f.error_action, "template");
        assert!(f.error.contains("Power Automate"));
        // The service's own answer (a raw 500) never shows.
        f.failed(&CreateFlowError::Api(teams_proto::Error::Protocol(
            r#"HTTP 500: {"error":{"code":"ArgumentNullException"}}"#.into(),
        )));
        assert_eq!(f.error, CREATE_FAILED);
        assert_eq!(f.error_action, "");
        // Picking again clears the error.
        f.failed(&CreateFlowError::NoTeamsConnection);
        f.pick_channel("19:c1");
        assert!(f.error.is_empty() && f.error_action.is_empty());
    }

    #[test]
    fn templates_the_app_builds_come_first_and_the_others_open_power_automate() {
        let mut c = Create {
            templates: vec![
                template("mail", &["shared_office365", "shared_teams"]),
                webhook(),
                template("chat", &["shared_teams"]),
                template("forms", &["shared_microsoftforms"]),
            ],
            loaded: true,
            ..Default::default()
        };
        let d = c.data(true, false);
        assert_eq!(d.templates_state, "");
        assert!(d.scratch);
        let cards: Vec<(&str, bool)> = d
            .templates
            .iter()
            .map(|t| (t.id.as_str(), t.native))
            .collect();
        assert_eq!(
            cards,
            [
                (WEBHOOK_TEMPLATE_ID, true),
                ("chat", true),
                ("mail", false),
                ("forms", false)
            ]
        );
        // Loading, a failed read, and no environment yet: no cards, a quiet state instead.
        c.loading = true;
        assert_eq!(c.data(true, false).templates_state, "loading");
        assert!(c.data(true, false).templates.is_empty());
        c.loading = false;
        assert_eq!(c.data(false, true).templates_state, "loading");
        assert_eq!(c.data(false, false).templates_state, "failed");
        assert!(!c.data(false, false).scratch);
        c.failed = true;
        let d = c.data(true, false);
        assert_eq!(d.templates_state, "failed");
        assert!(d.scratch, "Build from scratch still works");
        // At most six cards.
        c.failed = false;
        c.templates = (0..9).map(|i| template(&format!("t{i}"), &[])).collect();
        assert_eq!(c.data(true, false).templates.len(), MAX_CARDS);
    }

    #[test]
    fn power_automate_links_name_the_environment() {
        assert_eq!(
            scratch_link("Default-demo"),
            "https://make.powerautomate.com/environments/Default-demo/create"
        );
        assert_eq!(
            connections_link("Default-demo"),
            "https://make.powerautomate.com/environments/Default-demo/connections"
        );
    }
}
