//! Creating and renaming a Power Automate "webhook to channel" workflow.
//!
//! Verified live in the 2026-12-05 spike (see `docs/egm/workflows_create_investigation.md`):
//!
//! - the user's Teams connection comes from the Power Platform connectivity API
//!   (`<env-host>/connectivity/connections`), which takes a `service.powerapps.com` token (see
//!   [`Audience::power_platform`]);
//! - a template's definition comes from the flow API with `$expand=definition,…`;
//! - the classic `POST …/environments/{env}/flows` creates the flow (HTTP 201) when the body
//!   carries the definition, a `shared_teams` connection reference and the environment;
//! - the team and the channel must be written as LITERALS into every `PostCardToConversation`
//!   action, besides the `teams.group` / `teams.channel` parameter defaults. Without the
//!   literals the flow runs but the channel-filtered list does not return it;
//! - a rename must `PATCH` the whole flow: `displayName` alone gets HTTP 500.
//!
//! Template shapes beyond what the spike dumped (the template list answer, where the connector
//! names sit) are read leniently and are covered by synthetic fixtures only.

use super::{Flow, flow_from, url};
use crate::broker::Audience;
use crate::client::{Client, RawBody};
use crate::endpoints::Endpoint;
use crate::error::{Error, Result};
use crate::graph::{str_of, values};
use crate::logsafe;
use reqwest::Method;
use serde_json::{Map, Value, json};

/// "Send webhook alerts to a channel": the template that needs only a team and a channel, the
/// one the app builds natively. Known good (about 1.8 million uses); use it when the template
/// search fails or does not list it.
pub const WEBHOOK_TEMPLATE_ID: &str = "d271a6f01c2545a28348d8f2cddf4c8f";
/// The title of [`WEBHOOK_TEMPLATE_ID`].
pub const WEBHOOK_TEMPLATE_TITLE: &str = "Send webhook alerts to a channel";

/// The Microsoft Teams connector.
const TEAMS_CONNECTOR: &str = "shared_teams";
const TEAMS_API_ID: &str = "/providers/Microsoft.PowerApps/apis/shared_teams";
const POST_CARD: &str = "PostCardToConversation";
/// Definition parameters the app fills itself. Any other one is an input it cannot ask for.
const OWN_PARAMETERS: [&str; 4] = [
    "$connections",
    "$authentication",
    "teams.group",
    "teams.channel",
];

/// Why a workflow could not be created. The `Display` text is plain words, fit for a banner.
#[derive(Debug, thiserror::Error)]
pub enum CreateFlowError {
    /// The account has no Microsoft Teams connection for workflows.
    #[error(
        "Workflows has no Microsoft Teams connection for this account yet. Open Power Automate once and connect Microsoft Teams, then try again."
    )]
    NoTeamsConnection,
    /// A Teams connection exists but is not in the Connected state.
    #[error(
        "The Microsoft Teams connection used by workflows needs to be signed in again. Open Power Automate, fix the connection, then try again."
    )]
    TeamsConnectionNotReady,
    /// The template needs more than a team and a channel.
    #[error(
        "This workflow needs more than a team and a channel, so it has to be set up in Power Automate."
    )]
    NeedsOtherInputs,
    /// The template answer has no definition.
    #[error("The workflow template could not be read.")]
    NoDefinition,
    /// The environment's Power Platform address could not be worked out from its id.
    #[error("The workflow environment is not supported here, so the workflow cannot be created.")]
    NoEnvironmentHost,
    /// The service refused or did not answer.
    #[error(transparent)]
    Api(#[from] Error),
}

// ---------------------------------------------------------------------------------------------
// Environment host and token
// ---------------------------------------------------------------------------------------------

/// The Power Platform API host of an environment: `Default-<guid>` gives
/// `default<first 30 hex>.<last 2 hex>.environment.api.powerplatform.com`, and a plain guid the
/// same without `default`. `None` for any other name.
pub fn power_platform_host(env: &str) -> Option<String> {
    let (prefix, guid) = match env.strip_prefix("Default-") {
        Some(g) => ("default", g),
        None => ("", env),
    };
    let hex = guid.replace('-', "").to_ascii_lowercase();
    if hex.len() != 32 || !hex.chars().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    let (head, tail) = hex.split_at(30);
    Some(format!(
        "{prefix}{head}.{tail}.environment.api.powerplatform.com"
    ))
}

/// `GET https://<env-host>/connectivity/connections`: the user's connections in `env`.
pub fn connections_url(env: &str) -> Option<String> {
    let host = power_platform_host(env)?;
    Some(format!(
        "https://{host}/connectivity/connections?api-version=1"
    ))
}

// ---------------------------------------------------------------------------------------------
// The Teams connection
// ---------------------------------------------------------------------------------------------

/// The user's Microsoft Teams connection.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TeamsConnection {
    /// The connection's name (its id), what a flow's `connectionName` holds.
    pub name: String,
    pub display_name: String,
}

/// True when `s` has a path segment `shared_teams` (an api id, or a connection's resource id).
fn names_teams(s: &str) -> bool {
    s.split('/')
        .any(|p| p.eq_ignore_ascii_case(TEAMS_CONNECTOR))
}

fn is_teams_connection(c: &Value) -> bool {
    let p = &c["properties"];
    [
        c["id"].as_str(),
        p["apiId"].as_str(),
        p["api"]["id"].as_str(),
        p["api"]["name"].as_str(),
        p["connectorName"].as_str(),
    ]
    .into_iter()
    .flatten()
    .any(names_teams)
}

fn is_connected(c: &Value) -> bool {
    let p = &c["properties"];
    let ok = |s: &Value| {
        s.as_str()
            .is_some_and(|s| s.eq_ignore_ascii_case("Connected"))
    };
    p["statuses"]
        .as_array()
        .is_some_and(|a| a.iter().any(|s| ok(&s["status"])))
        || ok(&p["status"])
}

/// The user's `shared_teams` connection that is Connected, from the connections answer.
pub fn pick_teams_connection(v: &Value) -> std::result::Result<TeamsConnection, CreateFlowError> {
    let teams: Vec<&Value> = values(v)
        .iter()
        .filter(|c| is_teams_connection(c))
        .collect();
    if teams.is_empty() {
        return Err(CreateFlowError::NoTeamsConnection);
    }
    teams
        .into_iter()
        .filter(|c| is_connected(c))
        .find_map(|c| {
            Some(TeamsConnection {
                name: str_of(c, "name")?,
                display_name: str_of(&c["properties"], "displayName").unwrap_or_default(),
            })
        })
        .ok_or(CreateFlowError::TeamsConnectionNotReady)
}

// ---------------------------------------------------------------------------------------------
// Templates
// ---------------------------------------------------------------------------------------------

/// A public workflow template (one entry of the search).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FlowTemplate {
    pub id: String,
    pub title: String,
    pub description: String,
    /// The connectors the template uses (`shared_teams`, `shared_office365`, …), lower case.
    /// Empty when the answer does not say.
    pub connectors: Vec<String>,
}

impl FlowTemplate {
    /// True when the template needs only Microsoft Teams, so the app can build it from a team
    /// and a channel. The known webhook template counts even when the answer lists no
    /// connectors; any other template counts only when it names Teams as its sole connector. The
    /// definition has the last word ([`TemplateDetail::can_build_natively`]).
    pub fn teams_only(&self) -> bool {
        self.id == WEBHOOK_TEMPLATE_ID || connectors_are_teams_only(&self.connectors)
    }
}

fn connectors_are_teams_only(connectors: &[String]) -> bool {
    !connectors.is_empty() && connectors.iter().all(|c| c == TEAMS_CONNECTOR)
}

/// The connector names of a `connectionReferences` value (an object keyed by reference name, or
/// an array): each from the entry's api name or id, else from its key.
fn connector_names(refs: &Value) -> Vec<String> {
    // A key such as `shared_teams_1` names the connector without its counter.
    let plain_key = |k: &str| match k.rsplit_once('_') {
        Some((head, n)) if !n.is_empty() && n.chars().all(|c| c.is_ascii_digit()) => {
            head.to_owned()
        }
        _ => k.to_owned(),
    };
    let name_of = |key: Option<&str>, e: &Value| -> Option<String> {
        let from_api = e["api"]["name"]
            .as_str()
            .or_else(|| e["id"].as_str())
            .or_else(|| e["apiId"].as_str())
            .and_then(|s| s.trim_end_matches('/').rsplit('/').next())
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        from_api
            .or_else(|| key.map(plain_key))
            .map(|n| n.to_ascii_lowercase())
    };
    let mut out: Vec<String> = Vec::new();
    let mut add = |n: Option<String>| {
        if let Some(n) = n
            && !n.is_empty()
            && !out.contains(&n)
        {
            out.push(n);
        }
    };
    match refs {
        Value::Object(m) => m.iter().for_each(|(k, e)| add(name_of(Some(k), e))),
        Value::Array(a) => a.iter().for_each(|e| add(name_of(None, e))),
        _ => {}
    }
    out
}

/// The templates of a search answer. Entries without an id are skipped.
pub fn parse_templates(v: &Value) -> Vec<FlowTemplate> {
    values(v)
        .iter()
        .filter_map(|t| {
            let p = &t["properties"];
            Some(FlowTemplate {
                id: str_of(t, "name")?,
                title: str_of(p, "displayName").unwrap_or_default(),
                description: str_of(p, "description")
                    .or_else(|| str_of(p, "summary"))
                    .unwrap_or_default(),
                connectors: connector_names(&p["connectionReferences"]),
            })
        })
        .collect()
}

/// `templates` with [`WEBHOOK_TEMPLATE_ID`] added in front when the search did not list it.
pub fn with_webhook_fallback(mut templates: Vec<FlowTemplate>) -> Vec<FlowTemplate> {
    if !templates.iter().any(|t| t.id == WEBHOOK_TEMPLATE_ID) {
        templates.insert(
            0,
            FlowTemplate {
                id: WEBHOOK_TEMPLATE_ID.into(),
                title: WEBHOOK_TEMPLATE_TITLE.into(),
                description: String::new(),
                connectors: vec![TEAMS_CONNECTOR.into()],
            },
        );
    }
    templates
}

/// A template with its definition.
#[derive(Debug, Clone, PartialEq)]
pub struct TemplateDetail {
    pub id: String,
    pub title: String,
    pub definition: Value,
    pub connectors: Vec<String>,
}

impl TemplateDetail {
    /// True when the app can build this template from a team and a channel alone: Microsoft
    /// Teams is its only connector and its definition has no parameter besides `teams.group`
    /// and `teams.channel`.
    pub fn can_build_natively(&self) -> bool {
        connectors_are_teams_only(&self.connectors)
            && self.definition["parameters"]
                .as_object()
                .is_none_or(|m| m.keys().all(|k| OWN_PARAMETERS.contains(&k.as_str())))
    }
}

/// The first object with both `triggers` and `actions`: a workflow definition.
fn find_definition(v: &Value) -> Option<&Value> {
    match v {
        Value::Object(m) => {
            if m.contains_key("triggers") && m.contains_key("actions") {
                return Some(v);
            }
            m.values().find_map(find_definition)
        }
        Value::Array(a) => a.iter().find_map(find_definition),
        _ => None,
    }
}

/// A template detail answer (asked with the definition and the connection references).
/// `None` when it has no definition.
pub fn parse_template_detail(v: &Value) -> Option<TemplateDetail> {
    let p = &v["properties"];
    let definition = if p["definition"].is_object() {
        p["definition"].clone()
    } else {
        find_definition(v)?.clone()
    };
    Some(TemplateDetail {
        id: str_of(v, "name")?,
        title: str_of(p, "displayName").unwrap_or_default(),
        definition,
        connectors: connector_names(&p["connectionReferences"]),
    })
}

/// The Power Automate page that creates a flow from a template, for a template the app cannot
/// build itself.
pub fn open_in_power_automate_url(template_id: &str, environment: &str) -> String {
    let mut u = ::url::Url::parse("https://make.powerautomate.com/teams/store/flowCreation")
        .expect("static url");
    u.query_pairs_mut()
        .append_pair("templateId", template_id)
        .append_pair("environment", environment);
    u.into()
}

/// The name the create form of Teams prefills: "Send webhook alerts to <channel>".
pub fn default_display_name(channel_name: &str) -> String {
    match channel_name.trim() {
        "" => WEBHOOK_TEMPLATE_TITLE.to_owned(),
        n => format!("Send webhook alerts to {n}"),
    }
}

// ---------------------------------------------------------------------------------------------
// The create and rename bodies
// ---------------------------------------------------------------------------------------------

/// What a new flow needs besides the template's definition.
#[derive(Debug, Clone, Copy)]
pub struct NewFlow<'a> {
    pub display_name: &'a str,
    /// The environment's name (its id).
    pub environment: &'a str,
    /// The [`TeamsConnection::name`].
    pub connection_name: &'a str,
    /// The team's group id.
    pub group_id: &'a str,
    /// The channel's thread id.
    pub channel_id: &'a str,
}

/// True for an action that posts a card: `inputs.host.operationId` (or `inputs.operationId`) is
/// `PostCardToConversation`.
fn is_post_card(action: &Map<String, Value>) -> bool {
    let Some(inputs) = action.get("inputs") else {
        return false;
    };
    inputs["host"]["operationId"]
        .as_str()
        .or_else(|| inputs["operationId"].as_str())
        == Some(POST_CARD)
}

/// Writes the team and the channel as literals into every post action of `v` (any depth: scopes,
/// loops, conditions, branches). Returns how many actions it filled. Null and other non-object
/// nodes are skipped.
fn fill_post_actions(v: &mut Value, group: &str, channel: &str) -> usize {
    let mut n = 0;
    match v {
        Value::Object(m) => {
            if is_post_card(m)
                && let Some(inputs) = m.get_mut("inputs").and_then(Value::as_object_mut)
            {
                if !inputs.get("parameters").is_some_and(Value::is_object) {
                    inputs.insert("parameters".into(), json!({}));
                }
                if let Some(params) = inputs.get_mut("parameters").and_then(Value::as_object_mut) {
                    params.insert("body/recipient/groupId".into(), json!(group));
                    params.insert("body/recipient/channelId".into(), json!(channel));
                    if let Some(r) = params
                        .get_mut("body/recipient")
                        .and_then(Value::as_object_mut)
                    {
                        r.insert("groupId".into(), json!(group));
                        r.insert("channelId".into(), json!(channel));
                    }
                    n += 1;
                }
            }
            for c in m.values_mut() {
                n += fill_post_actions(c, group, channel);
            }
        }
        Value::Array(a) => {
            for c in a {
                n += fill_post_actions(c, group, channel);
            }
        }
        _ => {}
    }
    n
}

/// The body of `POST …/flows` for a template's `definition`: the definition with the team and
/// channel filled in (literals in every post action, and the `teams.group` / `teams.channel`
/// parameter defaults), a `shared_teams` connection reference and the environment.
///
/// [`CreateFlowError::NeedsOtherInputs`] when the definition has no post action: the flow would
/// not belong to any channel.
pub fn create_body(
    definition: &Value,
    new: &NewFlow<'_>,
) -> std::result::Result<Value, CreateFlowError> {
    let mut def = definition.clone();
    if fill_post_actions(&mut def, new.group_id, new.channel_id) == 0 {
        return Err(CreateFlowError::NeedsOtherInputs);
    }
    for (name, value) in [
        ("teams.group", new.group_id),
        ("teams.channel", new.channel_id),
    ] {
        // `get_mut`, not indexing: `IndexMut` on a `Value` adds a null entry for a missing key.
        if let Some(p) = def
            .get_mut("parameters")
            .and_then(|ps| ps.get_mut(name))
            .and_then(Value::as_object_mut)
        {
            p.insert("defaultValue".into(), json!(value));
        }
    }
    Ok(json!({
        "properties": {
            "displayName": new.display_name,
            "definition": def,
            "connectionReferences": {
                "shared_teams": {
                    "connectionName": new.connection_name,
                    "id": TEAMS_API_ID,
                    "source": "Embedded"
                }
            },
            "flowFailureAlertSubscribed": false,
            "environment": {"name": new.environment}
        }
    }))
}

/// The body of the rename `PATCH`, from the flow's answer (asked with its definition): the whole
/// flow with a new `displayName`. `extended` adds `environment`, `templateName` and `plan` of the
/// current flow, the fuller body the spike kept as its second try. `None` when the answer has no
/// definition.
pub fn rename_body(current: &Value, name: &str, extended: bool) -> Option<Value> {
    let p = &current["properties"];
    let definition = if p["definition"].is_object() {
        p["definition"].clone()
    } else {
        find_definition(p)?.clone()
    };
    let references = if p["connectionReferences"].is_object() {
        p["connectionReferences"].clone()
    } else {
        json!({})
    };
    let mut props = json!({
        "displayName": name,
        "definition": definition,
        "connectionReferences": references
    });
    if extended {
        if p["environment"].is_object() {
            props["environment"] = p["environment"].clone();
        }
        for key in ["templateName", "plan"] {
            if !p[key].is_null() {
                props[key] = p[key].clone();
            }
        }
    }
    Some(json!({"properties": props}))
}

// ---------------------------------------------------------------------------------------------
// The client
// ---------------------------------------------------------------------------------------------

impl Audience {
    /// The audiences that can read the Power Platform connectivity API, in the order to try: the
    /// `service.powerapps.com` resource with and without its trailing slash (Power Automate asks
    /// for the first), then the Power Platform API. The tokens of all three were granted live
    /// (spike, 2026-12-05); which one the API takes is not recorded, so a refusal or a 401/403
    /// goes on to the next. Built directly: [`Audience::app`] refuses a trailing slash.
    pub fn power_platform() -> [Audience; 3] {
        crate::broker::POWER_PLATFORM_RESOURCES.map(|r| Audience::App(r.to_owned()))
    }
}

impl Client {
    /// `GET` on the Power Platform API, trying each token of [`Audience::power_platform`].
    async fn power_platform_get(&self, url: &str, label: &'static str) -> Result<Value> {
        let mut last = None;
        for aud in Audience::power_platform() {
            match self
                .request_raw_as(&aud, Method::GET, url, RawBody::None, &[])
                .await
            {
                Ok(r) if (200..300).contains(&r.status) => {
                    return Ok(serde_json::from_slice(&r.body)?);
                }
                Ok(r) => {
                    let text = String::from_utf8_lossy(&r.body);
                    let err = Error::status(label, r.status, &logsafe::text(&text));
                    if r.status != 401 && r.status != 403 {
                        return Err(err);
                    }
                    last = Some(err);
                }
                Err(e @ Error::Http(_)) => return Err(e),
                // The token itself was refused (or this client cannot send): try the next one.
                Err(e) => last = Some(e),
            }
        }
        Err(last.unwrap_or_else(|| Error::Protocol("no token for the Power Platform API".into())))
    }

    /// The user's connected Microsoft Teams connection in `environment`.
    pub async fn teams_connection(
        &self,
        environment: &str,
    ) -> std::result::Result<TeamsConnection, CreateFlowError> {
        let url = connections_url(environment).ok_or(CreateFlowError::NoEnvironmentHost)?;
        let v = self
            .power_platform_get(&url, "flow_list_connections")
            .await?;
        pick_teams_connection(&v)
    }

    /// The public templates that match "webhook", with the known webhook template added when the
    /// search does not list it.
    pub async fn webhook_templates(&self) -> Result<Vec<FlowTemplate>> {
        let u = url(
            &["galleries", "public", "templates"],
            "&$search=webhook&$top=20",
        );
        let v = self
            .json_as(
                Endpoint::Graph("flow_list_templates"),
                &Audience::Flow,
                Method::GET,
                &u,
                None,
            )
            .await?;
        Ok(with_webhook_fallback(parse_templates(&v)))
    }

    /// A template with its definition and connection references.
    pub async fn flow_template(
        &self,
        environment: &str,
        template_id: &str,
    ) -> std::result::Result<TemplateDetail, CreateFlowError> {
        let u = url(
            &[
                "environments",
                environment,
                "galleries",
                "public",
                "templates",
                template_id,
            ],
            "&$expand=definition,connectionReferences.api.properties",
        );
        let v = self
            .json_as(
                Endpoint::Graph("flow_get_template"),
                &Audience::Flow,
                Method::GET,
                &u,
                None,
            )
            .await?;
        parse_template_detail(&v).ok_or(CreateFlowError::NoDefinition)
    }

    /// Creates a flow: `POST …/environments/{environment}/flows` with a [`create_body`]. The
    /// service answers 201 with the new flow (state Started).
    pub async fn create_flow(&self, environment: &str, body: &Value) -> Result<Flow> {
        let u = url(&["environments", environment, "flows"], "");
        let v = self
            .json_as(
                Endpoint::Graph("flow_create"),
                &Audience::Flow,
                Method::POST,
                &u,
                Some(body),
            )
            .await?;
        flow_from(&v).ok_or_else(|| Error::Protocol("the new flow has no id".into()))
    }

    /// Creates the webhook-to-channel flow from a template: finds the user's Teams connection,
    /// reads the template, fills in the team and channel and creates the flow.
    /// [`CreateFlowError::NeedsOtherInputs`] for a template that needs more than a team and a
    /// channel (open it with [`open_in_power_automate_url`] instead).
    pub async fn create_webhook_flow(
        &self,
        environment: &str,
        template_id: &str,
        group_id: &str,
        channel_id: &str,
        display_name: &str,
    ) -> std::result::Result<Flow, CreateFlowError> {
        let template = self.flow_template(environment, template_id).await?;
        if !template.can_build_natively() {
            return Err(CreateFlowError::NeedsOtherInputs);
        }
        let connection = self.teams_connection(environment).await?;
        let body = create_body(
            &template.definition,
            &NewFlow {
                display_name,
                environment,
                connection_name: &connection.name,
                group_id,
                channel_id,
            },
        )?;
        Ok(self.create_flow(environment, &body).await?)
    }

    /// Renames a flow: reads it with its definition, then `PATCH`es the whole flow with the new
    /// `displayName` (`displayName` alone gets HTTP 500). When the service refuses the first
    /// body, the fuller one ([`rename_body`] with `extended`) is tried once.
    pub async fn rename_flow(&self, environment: &str, flow_id: &str, name: &str) -> Result<()> {
        let path = ["environments", environment, "flows", flow_id];
        let get = url(
            &path,
            "&$expand=properties.definition,properties.connectionReferences",
        );
        let current = self
            .json_as(
                Endpoint::Graph("flow_get"),
                &Audience::Flow,
                Method::GET,
                &get,
                None,
            )
            .await?;
        let patch = url(&path, "");
        let mut last = None;
        for extended in [false, true] {
            let body = rename_body(&current, name, extended)
                .ok_or_else(|| Error::Protocol("the flow has no definition".into()))?;
            match self
                .json_as(
                    Endpoint::Graph("flow_rename"),
                    &Audience::Flow,
                    Method::PATCH,
                    &patch,
                    Some(&body),
                )
                .await
            {
                Ok(_) => return Ok(()),
                Err(e @ Error::Status { status, .. }) if status >= 400 => last = Some(e),
                Err(e) => return Err(e),
            }
        }
        Err(last.expect("two tries ran"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const GROUP: &str = "00000000-aaaa-bbbb-cccc-000000000001";
    const CHANNEL: &str = "19:synthetic-channel@thread.tacv2";

    fn post(group: Value, channel: Value) -> Value {
        json!({
            "type": "OpenApiConnection",
            "inputs": {
                "host": {
                    "connectionName": "shared_teams",
                    "operationId": "PostCardToConversation",
                    "apiId": TEAMS_API_ID
                },
                "parameters": {
                    "poster": "Flow bot",
                    "location": "Channel",
                    "body/recipient/groupId": group,
                    "body/recipient/channelId": channel,
                    "body/messageBody": "@items('Apply_to_each')?['content']"
                }
            }
        })
    }

    fn definition() -> Value {
        let parm = |s: &str| json!(format!("@parameters('{s}')"));
        json!({
            "$schema": "https://schema.management.azure.com/providers/Microsoft.Logic/schemas/2016-06-01/workflowdefinition.json#",
            "parameters": {
                "$connections": {"defaultValue": {}, "type": "Object"},
                "$authentication": {"defaultValue": {}, "type": "SecureObject"},
                "teams.group": {"defaultValue": "", "type": "String"},
                "teams.channel": {"defaultValue": "", "type": "String"}
            },
            "triggers": {"manual": {"type": "Request", "kind": "TeamsWebhookV2"}},
            "actions": {
                "Apply_to_each": {
                    "type": "Foreach",
                    "foreach": "@triggerBody()?['attachments']",
                    "actions": {
                        "Post_card": post(parm("teams.group"), parm("teams.channel"))
                    }
                },
                "Check": {
                    "type": "If",
                    "actions": {"Post_inside_if": post(json!("@"), json!("@"))},
                    "else": {"actions": {"Post_in_else": post(json!(""), json!(""))}}
                },
                "Null_action": null,
                "Other": {
                    "type": "OpenApiConnection",
                    "inputs": {
                        "host": {"operationId": "GetChannel"},
                        "parameters": {"body/recipient/groupId": "keep"}
                    }
                }
            }
        })
    }

    fn new_flow() -> NewFlow<'static> {
        NewFlow {
            display_name: "Send webhook alerts to Alerts",
            environment: "Default-11111111-2222-3333-4444-555555555555",
            connection_name: "shared-teams-conn-1",
            group_id: GROUP,
            channel_id: CHANNEL,
        }
    }

    #[test]
    fn host_of_the_default_environment() {
        assert_eq!(
            power_platform_host("Default-11111111-2222-3333-4444-555555555555").unwrap(),
            "default111111112222333344445555555555.55.environment.api.powerplatform.com"
        );
        assert_eq!(
            connections_url("Default-11111111-2222-3333-4444-555555555555").unwrap(),
            "https://default111111112222333344445555555555.55.environment.api.powerplatform.com/connectivity/connections?api-version=1"
        );
    }

    #[test]
    fn host_of_a_plain_guid_environment_and_of_a_bad_name() {
        assert_eq!(
            power_platform_host("AAAAAAAA-bbbb-cccc-dddd-eeeeeeeeeeee").unwrap(),
            "aaaaaaaabbbbccccddddeeeeeeeeee.ee.environment.api.powerplatform.com"
        );
        assert_eq!(power_platform_host("~default"), None);
        assert_eq!(power_platform_host("Default-123"), None);
        assert_eq!(
            power_platform_host("Default-zzzzzzzz-2222-3333-4444-555555555555"),
            None
        );
        assert_eq!(connections_url("~default"), None);
    }

    #[test]
    fn the_power_platform_audiences_are_the_powerapps_forms_then_the_platform_api() {
        let res: Vec<String> = Audience::power_platform()
            .iter()
            .map(Audience::resource)
            .collect();
        assert_eq!(
            res,
            [
                "https://service.powerapps.com/",
                "https://service.powerapps.com",
                "https://api.powerplatform.com"
            ]
        );
    }

    fn conn(name: &str, api: &str, status: &str) -> Value {
        json!({
            "name": name,
            "id": format!("/providers/Microsoft.PowerApps/apis/{api}/connections/{name}"),
            "properties": {
                "apiId": format!("/providers/Microsoft.PowerApps/apis/{api}"),
                "displayName": format!("{api} connection"),
                "statuses": [{"status": status}]
            }
        })
    }

    #[test]
    fn picks_the_connected_teams_connection() {
        let v = json!({"value": [
            conn("c-mail", "shared_office365", "Connected"),
            conn("c-old", "shared_teams", "Error"),
            conn("c-teams", "shared_teams", "Connected"),
        ]});
        let c = pick_teams_connection(&v).unwrap();
        assert_eq!(c.name, "c-teams");
        assert_eq!(c.display_name, "shared_teams connection");
    }

    #[test]
    fn a_teams_connection_found_by_the_api_object_or_the_status_field() {
        let v = json!({"value": [{
            "name": "c1",
            "properties": {"api": {"name": "shared_teams"}, "status": "connected"}
        }]});
        assert_eq!(pick_teams_connection(&v).unwrap().name, "c1");
    }

    #[test]
    fn no_teams_connection_and_a_broken_one_are_different_errors() {
        let none = json!({"value": [conn("c-mail", "shared_office365", "Connected")]});
        assert!(matches!(
            pick_teams_connection(&none),
            Err(CreateFlowError::NoTeamsConnection)
        ));
        assert!(matches!(
            pick_teams_connection(&json!({})),
            Err(CreateFlowError::NoTeamsConnection)
        ));
        let broken = json!({"value": [conn("c-old", "shared_teams", "Error")]});
        assert!(matches!(
            pick_teams_connection(&broken),
            Err(CreateFlowError::TeamsConnectionNotReady)
        ));
    }

    #[test]
    fn the_errors_read_in_plain_words() {
        for e in [
            CreateFlowError::NoTeamsConnection,
            CreateFlowError::TeamsConnectionNotReady,
            CreateFlowError::NeedsOtherInputs,
            CreateFlowError::NoDefinition,
            CreateFlowError::NoEnvironmentHost,
        ] {
            let text = e.to_string();
            assert!(
                !text.contains("shared_teams") && !text.contains("HTTP"),
                "{text}"
            );
        }
    }

    #[test]
    fn parses_templates_and_their_connectors() {
        let v = json!({"value": [
            {"name": "t1", "properties": {
                "displayName": "Send webhook alerts to a channel",
                "description": "Get updates in Teams.",
                "connectionReferences": {"shared_teams": {"id": "/providers/Microsoft.PowerApps/apis/shared_teams"}}}},
            {"name": "t2", "properties": {
                "displayName": "Webhook to mail",
                "connectionReferences": {
                    "shared_teams": {"api": {"name": "shared_teams"}},
                    "shared_office365": {"api": {"name": "shared_office365"}}}}},
            {"name": "t3", "properties": {"displayName": "Keyed only",
                "connectionReferences": {"shared_teams_1": {}}}},
            {"properties": {"displayName": "no id"}}
        ]});
        let t = parse_templates(&v);
        assert_eq!(t.len(), 3);
        assert_eq!(t[0].title, "Send webhook alerts to a channel");
        assert_eq!(t[0].description, "Get updates in Teams.");
        assert_eq!(t[0].connectors, ["shared_teams"]);
        assert!(t[0].teams_only());
        let mut both = t[1].connectors.clone();
        both.sort();
        assert_eq!(both, ["shared_office365", "shared_teams"]);
        assert!(!t[1].teams_only());
        assert_eq!(t[2].connectors, ["shared_teams"]);
    }

    #[test]
    fn a_template_that_lists_no_connectors_is_teams_only_only_when_it_is_the_known_one() {
        let known = FlowTemplate {
            id: WEBHOOK_TEMPLATE_ID.into(),
            title: String::new(),
            description: String::new(),
            connectors: vec![],
        };
        let other = FlowTemplate {
            id: "other".into(),
            ..known.clone()
        };
        assert!(known.teams_only());
        assert!(!other.teams_only());
    }

    #[test]
    fn the_known_template_is_added_when_the_search_misses_it() {
        let found = parse_templates(&json!({"value": [{"name": "t1", "properties": {}}]}));
        let t = with_webhook_fallback(found);
        assert_eq!(t.len(), 2);
        assert_eq!(t[0].id, WEBHOOK_TEMPLATE_ID);
        assert_eq!(t[0].title, "Send webhook alerts to a channel");
        assert!(t[0].teams_only());
        // Already listed: nothing added.
        let again = with_webhook_fallback(t);
        assert_eq!(again.len(), 2);
    }

    fn detail_answer() -> Value {
        json!({
            "name": WEBHOOK_TEMPLATE_ID,
            "properties": {
                "displayName": "Send webhook alerts to a channel",
                "definition": definition(),
                "connectionReferences": {"shared_teams": {
                    "api": {"name": "shared_teams", "properties": {}}}}
            }
        })
    }

    #[test]
    fn parses_the_template_detail() {
        let d = parse_template_detail(&detail_answer()).unwrap();
        assert_eq!(d.id, WEBHOOK_TEMPLATE_ID);
        assert_eq!(d.connectors, ["shared_teams"]);
        assert!(d.can_build_natively());
        // Without `$expand` there is no definition.
        let bare = json!({"name": "t", "properties": {"displayName": "x"}});
        assert_eq!(parse_template_detail(&bare), None);
    }

    #[test]
    fn the_definition_is_found_even_when_it_sits_elsewhere() {
        let v = json!({"name": "t", "properties": {"wrapper": {"definition2": {"triggers": {}, "actions": {}}}}});
        let d = parse_template_detail(&v).unwrap();
        assert!(d.definition["actions"].is_object());
    }

    #[test]
    fn a_template_with_other_connectors_or_extra_inputs_is_not_built_natively() {
        let mut d = parse_template_detail(&detail_answer()).unwrap();
        d.connectors.push("shared_office365".into());
        assert!(!d.can_build_natively());

        let mut d = parse_template_detail(&detail_answer()).unwrap();
        d.definition["parameters"]["recipient"] = json!({"type": "String"});
        assert!(!d.can_build_natively());

        let mut d = parse_template_detail(&detail_answer()).unwrap();
        d.connectors.clear();
        assert!(!d.can_build_natively());
    }

    #[test]
    fn the_power_automate_url_names_the_template_and_the_environment() {
        assert_eq!(
            open_in_power_automate_url("abc123", "Default-1"),
            "https://make.powerautomate.com/teams/store/flowCreation?templateId=abc123&environment=Default-1"
        );
    }

    #[test]
    fn the_default_name_follows_the_channel() {
        assert_eq!(
            default_display_name("Build alerts"),
            "Send webhook alerts to Build alerts"
        );
        assert_eq!(
            default_display_name("  "),
            "Send webhook alerts to a channel"
        );
    }

    #[test]
    fn the_create_body_has_the_verified_shape() {
        let body = create_body(&definition(), &new_flow()).unwrap();
        let p = &body["properties"];
        assert_eq!(p["displayName"], "Send webhook alerts to Alerts");
        assert_eq!(
            p["connectionReferences"],
            json!({"shared_teams": {
                "connectionName": "shared-teams-conn-1",
                "id": "/providers/Microsoft.PowerApps/apis/shared_teams",
                "source": "Embedded"
            }})
        );
        assert_eq!(
            p["environment"],
            json!({"name": "Default-11111111-2222-3333-4444-555555555555"})
        );
        // The template's own parts are kept.
        assert_eq!(p["definition"]["triggers"], definition()["triggers"]);
        assert_eq!(
            p["definition"]["actions"]["Other"],
            definition()["actions"]["Other"]
        );
    }

    #[test]
    fn the_ids_are_literals_in_every_post_action_at_any_depth() {
        let body = create_body(&definition(), &new_flow()).unwrap();
        let acts = &body["properties"]["definition"]["actions"];
        for action in [
            &acts["Apply_to_each"]["actions"]["Post_card"],
            &acts["Check"]["actions"]["Post_inside_if"],
            &acts["Check"]["else"]["actions"]["Post_in_else"],
        ] {
            let params = &action["inputs"]["parameters"];
            assert_eq!(params["body/recipient/groupId"], GROUP);
            assert_eq!(params["body/recipient/channelId"], CHANNEL);
            // The other inputs are untouched.
            assert_eq!(params["poster"], "Flow bot");
            assert_eq!(params["location"], "Channel");
        }
    }

    #[test]
    fn only_post_actions_are_filled_and_nulls_are_skipped() {
        let body = create_body(&definition(), &new_flow()).unwrap();
        let acts = &body["properties"]["definition"]["actions"];
        assert!(acts["Null_action"].is_null());
        assert_eq!(
            acts["Other"]["inputs"]["parameters"]["body/recipient/groupId"],
            "keep"
        );
        assert!(
            acts["Other"]["inputs"]["parameters"]
                .get("body/recipient/channelId")
                .is_none()
        );
    }

    #[test]
    fn the_parameter_defaults_are_set() {
        let body = create_body(&definition(), &new_flow()).unwrap();
        let params = &body["properties"]["definition"]["parameters"];
        assert_eq!(params["teams.group"]["defaultValue"], GROUP);
        assert_eq!(params["teams.channel"]["defaultValue"], CHANNEL);
        assert_eq!(params["teams.group"]["type"], "String");
        // The other parameters keep their defaults and no parameter is invented.
        assert_eq!(
            params["$connections"],
            definition()["parameters"]["$connections"]
        );
        assert_eq!(params.as_object().unwrap().len(), 4);
    }

    #[test]
    fn the_given_definition_is_not_changed() {
        let def = definition();
        let _ = create_body(&def, &new_flow()).unwrap();
        assert_eq!(def, definition());
    }

    #[test]
    fn a_post_action_without_parameters_gets_them_and_a_nested_recipient_is_filled() {
        let def = json!({
            "parameters": {},
            "triggers": {},
            "actions": {
                "A": {"inputs": {"host": {"operationId": "PostCardToConversation"}}},
                "B": {"inputs": {"operationId": "PostCardToConversation",
                    "parameters": {"body/recipient": {"groupId": "x", "channelId": "y"}}}},
                "C": {"inputs": null, "type": "x"},
            }
        });
        let body = create_body(&def, &new_flow()).unwrap();
        let acts = &body["properties"]["definition"]["actions"];
        assert_eq!(
            acts["A"]["inputs"]["parameters"]["body/recipient/groupId"],
            GROUP
        );
        assert_eq!(
            acts["B"]["inputs"]["parameters"]["body/recipient"]["channelId"],
            CHANNEL
        );
        assert!(acts["C"]["inputs"].is_null());
        // No `teams.*` parameter in this definition: none is invented.
        assert_eq!(body["properties"]["definition"]["parameters"], json!({}));
    }

    #[test]
    fn a_definition_without_a_post_action_cannot_be_built() {
        let def = json!({"triggers": {}, "actions": {"A": {"inputs": {"host": {"operationId": "GetChannel"}}}}});
        assert!(matches!(
            create_body(&def, &new_flow()),
            Err(CreateFlowError::NeedsOtherInputs)
        ));
        assert!(matches!(
            create_body(&Value::Null, &new_flow()),
            Err(CreateFlowError::NeedsOtherInputs)
        ));
    }

    fn current_flow() -> Value {
        json!({
            "name": "flow-1",
            "properties": {
                "displayName": "Old name",
                "state": "Started",
                "definition": definition(),
                "connectionReferences": {"shared_teams": {"connectionName": "c1", "id": TEAMS_API_ID}},
                "environment": {"name": "Default-1", "id": "/x"},
                "templateName": "tmpl",
                "plan": {"name": "p"},
                "creator": {"userId": "ignored"}
            }
        })
    }

    #[test]
    fn the_rename_body_carries_the_whole_flow() {
        let b = rename_body(&current_flow(), "New name", false).unwrap();
        let p = b["properties"].as_object().unwrap();
        assert_eq!(p["displayName"], "New name");
        assert_eq!(p["definition"], definition());
        assert_eq!(
            p["connectionReferences"],
            json!({"shared_teams": {"connectionName": "c1", "id": TEAMS_API_ID}})
        );
        assert_eq!(p.len(), 3);
    }

    #[test]
    fn the_extended_rename_body_adds_environment_template_and_plan() {
        let b = rename_body(&current_flow(), "New name", true).unwrap();
        let p = &b["properties"];
        assert_eq!(p["environment"], json!({"name": "Default-1", "id": "/x"}));
        assert_eq!(p["templateName"], "tmpl");
        assert_eq!(p["plan"], json!({"name": "p"}));
        assert!(p.get("creator").is_none());
        // What the flow lacks is left out, not sent as null.
        let mut bare = current_flow();
        bare["properties"]["templateName"] = Value::Null;
        bare["properties"]["plan"] = Value::Null;
        let b = rename_body(&bare, "n", true).unwrap();
        assert!(b["properties"].get("templateName").is_none());
        assert!(b["properties"].get("plan").is_none());
    }

    #[test]
    fn a_rename_needs_the_definition() {
        let no_def = json!({"name": "f", "properties": {"displayName": "x"}});
        assert_eq!(rename_body(&no_def, "n", false), None);
        // No references: an empty object, as the service wants an object.
        let mut f = current_flow();
        f["properties"]["connectionReferences"] = Value::Null;
        assert_eq!(
            rename_body(&f, "n", false).unwrap()["properties"]["connectionReferences"],
            json!({})
        );
    }

    #[test]
    fn the_created_flow_answer_reads_as_a_flow_under_the_channel() {
        let body = create_body(&definition(), &new_flow()).unwrap();
        let answer = json!({
            "name": "new-flow-1",
            "properties": {
                "displayName": body["properties"]["displayName"],
                "state": "Started",
                "definition": body["properties"]["definition"],
            }
        });
        let f = flow_from(&answer).unwrap();
        assert_eq!(f.id, "new-flow-1");
        assert!(f.is_on());
        assert!(f.posts_to(GROUP, CHANNEL));
        assert!(flow_from(&json!({"properties": {}})).is_none());
    }
}
