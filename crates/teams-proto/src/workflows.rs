//! Workflows (Power Automate): environments, the user's flows and a flow's run history, plus the
//! requests that turn a flow on or off and run a manual one. The token audience is
//! `service.flow.microsoft.com`; the API host is `api.flow.microsoft.com`.
//!
//! The reads are verified live. The writes are NOT verified: `start` and `stop` follow the
//! Power Automate management API (`POST …/flows/{flow}/start` and `…/stop`); the manual run
//! (`POST …/flows/{flow}/triggers/manual/run`) is the request the maker portal's "Run" button is
//! known to send, and the trigger name `manual` is the default of "Manually trigger a flow".
//! None of them was sent against a real account.
//!
//! Also here: Delete and Rename (`DELETE` and `PATCH …/flows/{flow}`), the channel filter of the
//! list (`operations/any(… teams.groupId … teams.channelId …)`, which the Teams web client sends;
//! UNVERIFIED on this API version, so the answer is checked in the app too, see
//! [`channel_flow_ids`]) and the webhook link of a webhook flow ([`WebhookLink`], a secret).

use crate::broker::Audience;
use crate::client::{Client, RawBody};
use crate::endpoints::Endpoint;
use crate::error::{Error, Result};
use crate::graph::{Write, ms_of, str_of, values};
use crate::logsafe;
use reqwest::Method;
use serde_json::Value;

mod create;
pub use create::*;

const API: &str = "https://api.flow.microsoft.com/providers/Microsoft.ProcessSimple";
const VERSION: &str = "api-version=2016-11-01";

/// A Power Automate environment (the default one holds the user's flows).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FlowEnvironment {
    pub name: String,
    pub display_name: String,
    pub is_default: bool,
}

/// One of the user's flows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Flow {
    pub id: String,
    pub display_name: String,
    /// `Started`, `Stopped` or `Suspended`.
    pub state: String,
    pub created_ms: Option<i64>,
    pub modified_ms: Option<i64>,
    /// The trigger kind (`Button`, `TeamsWebhook`, …) or its type (`Recurrence`, …).
    pub trigger: Option<String>,
    pub action_count: usize,
    /// The channels the flow posts to, read from its definition. Empty when the answer did not
    /// carry the definition (only a list asked with `$expand=definition` does).
    pub targets: Vec<FlowTarget>,
    /// Other ids the answer gives the flow: its resource `id` (a path ending in the flow's name)
    /// and `properties.workflowEntityId`. The channel-filtered list does not name a flow the way
    /// the plain list does, so the flow is matched by any of them (see [`Flow::keys`]).
    pub aliases: Vec<String>,
}

/// A team (its group id) and one of its channels (the thread id) that a flow's Teams action
/// posts to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FlowTarget {
    pub group_id: String,
    pub channel_id: String,
}

/// A flow's name from any form of its id: the last path segment, so the resource path
/// `/providers/…/environments/{env}/flows/{name}` and the bare `{name}` give the same. The case
/// is kept (the flow's own requests use it).
pub fn flow_name(id: &str) -> &str {
    id.trim_end_matches('/')
        .rsplit('/')
        .next()
        .unwrap_or_default()
}

/// The key that matches two forms of one flow's id: [`flow_name`] in lower case. The plain list
/// and the channel-filtered list do not always name a flow the same way.
pub fn flow_key(id: &str) -> String {
    flow_name(id).to_ascii_lowercase()
}

impl Flow {
    /// See [`flow_key`].
    pub fn key(&self) -> String {
        flow_key(&self.id)
    }

    /// The [`flow_key`] of the id and of every alias, without repeats; two answers name the same
    /// flow when their keys meet.
    pub fn keys(&self) -> Vec<String> {
        let mut out = vec![self.key()];
        for a in &self.aliases {
            let k = flow_key(a);
            if !k.is_empty() && !out.contains(&k) {
                out.push(k);
            }
        }
        out
    }

    pub fn is_on(&self) -> bool {
        self.state == "Started"
    }

    /// A flow that starts when something calls its link: the Teams webhook templates
    /// (`TeamsWebhook`, `TeamsWebhookV2`) and "When an HTTP request is received" (`Http`).
    pub fn is_webhook(&self) -> bool {
        self.trigger
            .as_deref()
            .is_some_and(|k| k.starts_with("TeamsWebhook") || k == "Http")
    }

    /// Whether the flow's definition has an action that posts to this channel.
    pub fn posts_to(&self, group_id: &str, channel_id: &str) -> bool {
        self.targets.iter().any(|t| {
            t.group_id.eq_ignore_ascii_case(group_id)
                && t.channel_id.eq_ignore_ascii_case(channel_id)
        })
    }
}

/// The channels a flow definition posts to: every object that names a team and a channel the way
/// the Teams connector's post actions do (`body/recipient/groupId` and `body/recipient/channelId`
/// parameters, or a `body/recipient` object with `groupId` and `channelId`), at any depth.
fn collect_targets(v: &Value, out: &mut Vec<FlowTarget>) {
    match v {
        Value::Object(m) => {
            let pair = |g: Option<&Value>, c: Option<&Value>| {
                Some(FlowTarget {
                    group_id: g?.as_str()?.to_owned(),
                    channel_id: c?.as_str()?.to_owned(),
                })
            };
            let found = pair(
                m.get("body/recipient/groupId"),
                m.get("body/recipient/channelId"),
            )
            .or_else(|| {
                let r = m.get("body/recipient")?;
                pair(r.get("groupId"), r.get("channelId"))
            });
            if let Some(t) = found
                && !out.contains(&t)
            {
                out.push(t);
            }
            m.values().for_each(|c| collect_targets(c, out));
        }
        Value::Array(a) => a.iter().for_each(|c| collect_targets(c, out)),
        _ => {}
    }
}

/// One run of a flow.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FlowRun {
    pub id: String,
    /// `Succeeded`, `Failed`, `Running`, `Cancelled`, …
    pub status: String,
    pub start_ms: Option<i64>,
    pub end_ms: Option<i64>,
    pub trigger: Option<String>,
}

/// Environments from the list answer.
pub fn parse_environments(v: &Value) -> Vec<FlowEnvironment> {
    values(v)
        .iter()
        .filter_map(|e| {
            let p = &e["properties"];
            Some(FlowEnvironment {
                name: str_of(e, "name")?,
                display_name: str_of(p, "displayName").unwrap_or_default(),
                is_default: p["isDefault"].as_bool().unwrap_or(false),
            })
        })
        .collect()
}

/// Flows from the list answer.
pub fn parse_flows(v: &Value) -> Vec<Flow> {
    values(v).iter().filter_map(flow_from).collect()
}

/// One flow from its answer (a list entry, or the answer of a create or a get).
pub fn flow_from(f: &Value) -> Option<Flow> {
    let p = &f["properties"];
    let summary = &p["definitionSummary"];
    let kind_of = |t: &Value| str_of(t, "kind").or_else(|| str_of(t, "type"));
    // A create answer may carry the definition without its summary: the trigger and the actions
    // are read from the definition then.
    let definition = &p["definition"];
    let trigger = summary["triggers"].get(0).and_then(kind_of).or_else(|| {
        definition["triggers"]
            .as_object()
            .and_then(|m| m.values().next())
            .and_then(kind_of)
    });
    let action_count = summary["actions"]
        .as_array()
        .map(Vec::len)
        .or_else(|| definition["actions"].as_object().map(|m| m.len()))
        .unwrap_or(0);
    Some(Flow {
        id: str_of(f, "name")?,
        display_name: str_of(p, "displayName").unwrap_or_default(),
        state: str_of(p, "state").unwrap_or_default(),
        created_ms: ms_of(p, "createdTime"),
        modified_ms: ms_of(p, "lastModifiedTime"),
        trigger,
        action_count,
        targets: {
            let mut t = Vec::new();
            collect_targets(definition, &mut t);
            t
        },
        aliases: [str_of(f, "id"), str_of(p, "workflowEntityId")]
            .into_iter()
            .flatten()
            .collect(),
    })
}

/// Runs from the run-history answer.
pub fn parse_runs(v: &Value) -> Vec<FlowRun> {
    values(v)
        .iter()
        .filter_map(|r| {
            let p = &r["properties"];
            Some(FlowRun {
                id: str_of(r, "name")?,
                status: str_of(p, "status").unwrap_or_default(),
                start_ms: ms_of(p, "startTime"),
                end_ms: ms_of(p, "endTime"),
                trigger: str_of(&p["trigger"], "name"),
            })
        })
        .collect()
}

fn url(path: &[&str], extra: &str) -> String {
    let mut u = url::Url::parse(API).expect("static url");
    u.path_segments_mut()
        .expect("https url has a path")
        .extend(path);
    u.set_query(Some(&format!("{VERSION}{extra}")));
    u.into()
}

fn flow_call(method: Method, env: &str, flow: &str, tail: &[&str], body: Option<Value>) -> Write {
    let mut path = vec!["environments", env, "flows", flow];
    path.extend(tail);
    let mut w = Write::graph(method, url(&path, ""), body);
    w.audience = Audience::Flow;
    w
}

fn flow_write(env: &str, flow: &str, tail: &[&str], body: Option<Value>) -> Write {
    flow_call(Method::POST, env, flow, tail, body)
}

/// Turns a flow on: `POST …/flows/{flow}/start`. UNVERIFIED, never sent live.
pub fn start_request(env: &str, flow: &str) -> Write {
    flow_write(env, flow, &["start"], None)
}

/// Turns a flow off: `POST …/flows/{flow}/stop`. UNVERIFIED, never sent live.
pub fn stop_request(env: &str, flow: &str) -> Write {
    flow_write(env, flow, &["stop"], None)
}

/// Runs a manual (button) flow: `POST …/flows/{flow}/triggers/manual/run` with an empty
/// `inputs`. UNVERIFIED, never sent live.
pub fn run_request(env: &str, flow: &str) -> Write {
    flow_write(
        env,
        flow,
        &["triggers", "manual", "run"],
        Some(serde_json::json!({"inputs": {}})),
    )
}

/// Deletes a flow: `DELETE …/flows/{flow}` (what the Workflows app's Delete sends). UNVERIFIED
/// from this client id.
pub fn delete_request(env: &str, flow: &str) -> Write {
    flow_call(Method::DELETE, env, flow, &[], None)
}

/// Asks for a webhook flow's link: `POST …/flows/{flow}/triggers/manual/listCallbackUrl`. The
/// request carries nothing secret; its ANSWER does (see [`WebhookLink`]).
pub fn callback_url_request(env: &str, flow: &str) -> Write {
    flow_write(env, flow, &["triggers", "manual", "listCallbackUrl"], None)
}

/// The link that starts a webhook flow. Whoever holds it can start the flow (its `sig` is the
/// whole protection), so it is a secret like a token: copy it to the clipboard and drop it. It
/// has no `Display`, its `Debug` hides it, and nothing here logs it or keeps it.
#[derive(Clone, PartialEq, Eq)]
pub struct WebhookLink(String);

impl std::fmt::Debug for WebhookLink {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("WebhookLink(<hidden>)")
    }
}

impl WebhookLink {
    /// The link from the `listCallbackUrl` answer: `response.value`, or `value`. Only an https
    /// link counts.
    pub fn from_answer(v: &Value) -> Option<WebhookLink> {
        let link = v["response"]["value"]
            .as_str()
            .or_else(|| v["value"].as_str())?;
        link.starts_with("https://")
            .then(|| WebhookLink(link.to_owned()))
    }

    /// Wraps a link (the demo and the tests use this).
    pub fn new(link: &str) -> WebhookLink {
        WebhookLink(link.to_owned())
    }

    /// The whole link, for the clipboard and nothing else.
    pub fn expose(&self) -> &str {
        &self.0
    }
}

/// The OData filter of the flows that act in a channel, as the Teams web client sends it.
fn channel_filter(group_id: &str, channel_id: &str) -> String {
    let q = |s: &str| s.replace('\'', "''");
    format!(
        "&$filter=operations/any(operation: operation/teams.groupId eq '{}' and operation/teams.channelId eq '{}')&$expand=definition",
        q(group_id),
        q(channel_id)
    )
}

/// The ids of the flows that post to a channel, from two answers: `all` (the user's whole list)
/// and `scoped` (the list asked with the channel filter and the definitions).
///
/// - An empty `scoped` means no flow posts there.
/// - A flow in `scoped` that carries its definition is judged by it, whether or not the server
///   honoured the filter.
/// - With no definitions in the answer, a `scoped` shorter than `all` means the server filtered.
/// - Otherwise nothing can be said: `None`, and the caller shows every flow.
///
/// The ids are as `scoped` gives them, which need not be the form `all` uses: match them with
/// [`flow_key`].
pub fn channel_flow_ids(
    all: &[Flow],
    scoped: &[Flow],
    group_id: &str,
    channel_id: &str,
) -> Option<Vec<String>> {
    if scoped.is_empty() {
        return Some(Vec::new());
    }
    if scoped.iter().any(|f| !f.targets.is_empty()) {
        return Some(
            scoped
                .iter()
                .filter(|f| f.posts_to(group_id, channel_id))
                .map(|f| f.id.clone())
                .collect(),
        );
    }
    (scoped.len() < all.len()).then(|| scoped.iter().map(|f| f.id.clone()).collect())
}

impl Client {
    async fn flow_get(&self, endpoint: Endpoint, url: &str) -> Result<Value> {
        self.json_as(endpoint, &Audience::Flow, Method::GET, url, None)
            .await
    }

    /// The Power Automate environments the user can see.
    pub async fn flow_environments(&self) -> Result<Vec<FlowEnvironment>> {
        let v = self
            .flow_get(Endpoint::FlowListEnvironments, &url(&["environments"], ""))
            .await?;
        Ok(parse_environments(&v))
    }

    /// The flows the user owns or has access to in `environment`.
    pub async fn flows(&self, environment: &str) -> Result<Vec<Flow>> {
        self.flows_from(url(&["environments", environment, "flows"], ""))
            .await
    }

    /// The flows asked with the channel filter and their definitions (`targets` filled). Whether
    /// this API version honours the filter is unverified: judge the answer with
    /// [`channel_flow_ids`].
    pub async fn flows_in_channel(
        &self,
        environment: &str,
        group_id: &str,
        channel_id: &str,
    ) -> Result<Vec<Flow>> {
        let u = url(
            &["environments", environment, "flows"],
            &channel_filter(group_id, channel_id),
        );
        self.flows_from(u).await
    }

    async fn flows_from(&self, first: String) -> Result<Vec<Flow>> {
        let mut out = Vec::new();
        let mut next = Some(first);
        for _ in 0..10 {
            let Some(u) = next.take() else { break };
            let v = self.flow_get(Endpoint::FlowList, &u).await?;
            out.extend(parse_flows(&v));
            next = str_of(&v, "nextLink");
        }
        Ok(out)
    }

    /// A webhook flow's link. The answer is read here and never goes through `json_as` (the
    /// drift observer) or any log; a failure says only the status.
    pub async fn flow_callback_url(&self, environment: &str, flow_id: &str) -> Result<WebhookLink> {
        let w = callback_url_request(environment, flow_id);
        let r = self
            .request_raw_as(&w.audience, w.method.clone(), &w.url, RawBody::None, &[])
            .await?;
        let text = String::from_utf8_lossy(&r.body);
        let label = Endpoint::FlowListCallbackUrl.label();
        if !(200..300).contains(&r.status) {
            return Err(Error::status(label, r.status, &logsafe::text(&text)));
        }
        let answer: Value = serde_json::from_str(&text)?;
        WebhookLink::from_answer(&answer)
            .ok_or_else(|| Error::status(label, r.status, "the answer has no link"))
    }

    /// The newest `top` runs of a flow, newest first.
    pub async fn flow_runs(
        &self,
        environment: &str,
        flow_id: &str,
        top: u32,
    ) -> Result<Vec<FlowRun>> {
        let u = url(
            &["environments", environment, "flows", flow_id, "runs"],
            &format!("&$top={top}"),
        );
        let v = self.flow_get(Endpoint::FlowListRuns, &u).await?;
        Ok(parse_runs(&v))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn parses_environments() {
        let envs = parse_environments(&json!({"value":[
            {"name":"Default-1","properties":{"displayName":"Contoso (default)","isDefault":true}},
            {"properties":{}}]}));
        assert_eq!(envs.len(), 1);
        assert_eq!(envs[0].name, "Default-1");
        assert!(envs[0].is_default);
    }

    #[test]
    fn parses_flows() {
        let flows = parse_flows(&json!({"value":[
            {"name":"f1","properties":{"displayName":"Notify team","state":"Started",
              "createdTime":"2026-01-01T00:00:00Z","lastModifiedTime":"2026-01-02T00:00:00Z",
              "definitionSummary":{"triggers":[{"type":"Request","kind":"Button"}],
                                   "actions":[{"type":"Http"},{"type":"Compose"}]}}},
            {"name":"f2","properties":{"displayName":"Nightly","state":"Stopped",
              "definitionSummary":{"triggers":[{"type":"Recurrence"}],"actions":[]}}}]}));
        assert_eq!(flows[0].trigger.as_deref(), Some("Button"));
        assert_eq!(flows[0].action_count, 2);
        assert!(flows[0].is_on());
        assert_eq!(flows[0].modified_ms, Some(1_767_312_000_000));
        assert_eq!(flows[1].trigger.as_deref(), Some("Recurrence"));
        assert!(!flows[1].is_on());
        assert_eq!(flows[1].created_ms, None);
    }

    #[test]
    fn parses_runs() {
        let runs = parse_runs(&json!({"value":[
            {"name":"r1","properties":{"status":"Succeeded","startTime":"2026-01-02T00:00:00.1234567Z",
              "endTime":"2026-01-02T00:00:05Z","trigger":{"name":"manual"}}},
            {"name":"r2","properties":{"status":"Failed"}}],"nextLink":"x"}));
        assert_eq!(runs.len(), 2);
        assert_eq!(runs[0].status, "Succeeded");
        assert_eq!(runs[0].trigger.as_deref(), Some("manual"));
        assert_eq!(runs[0].end_ms.unwrap() - runs[0].start_ms.unwrap(), 4_877);
        assert_eq!(runs[1].start_ms, None);
    }

    #[test]
    fn flow_writes_post_to_the_flow_with_the_flow_audience() {
        let on = start_request("Default-1", "f 1");
        assert_eq!(on.method, Method::POST);
        assert_eq!(on.audience, Audience::Flow);
        assert_eq!(
            on.url,
            "https://api.flow.microsoft.com/providers/Microsoft.ProcessSimple/environments/Default-1/flows/f%201/start?api-version=2016-11-01"
        );
        assert!(
            stop_request("e", "f")
                .url
                .contains("/flows/f/stop?api-version=")
        );
        let run = run_request("e", "f");
        assert!(
            run.url
                .contains("/flows/f/triggers/manual/run?api-version=")
        );
        assert_eq!(
            run.body,
            crate::graph::WriteBody::Json(serde_json::json!({"inputs": {}}))
        );
    }

    const LINK: &str = "https://prod-00.westus.logic.azure.com:443/workflows/w1/triggers/manual/paths/invoke?api-version=2016-06-01&sp=%2Ftriggers%2Fmanual%2Frun&sv=1.0&sig=TOPSECRETSIG123";

    #[test]
    fn delete_and_the_link_request_use_the_flow_audience() {
        let del = delete_request("Default-1", "f 1");
        assert_eq!(del.method, Method::DELETE);
        assert_eq!(del.audience, Audience::Flow);
        assert_eq!(
            del.describe(),
            "DELETE https://api.flow.microsoft.com/providers/Microsoft.ProcessSimple/environments/Default-1/flows/f%201?api-version=2016-11-01"
        );
        let link = callback_url_request("e", "f");
        assert_eq!(link.method, Method::POST);
        assert_eq!(
            link.url,
            "https://api.flow.microsoft.com/providers/Microsoft.ProcessSimple/environments/e/flows/f/triggers/manual/listCallbackUrl?api-version=2016-11-01"
        );
        assert_eq!(link.body, crate::graph::WriteBody::None);
    }

    #[test]
    fn a_create_answer_without_a_summary_reads_its_trigger_and_actions_from_the_definition() {
        let answer = json!({"name": "new-1", "properties": {"displayName": "Alerts", "state": "Started",
        "definition": {
            "triggers": {"manual": {"type": "Request", "kind": "TeamsWebhookV2"}},
            "actions": {"Post_card": {"type": "OpenApiConnection", "inputs": {"parameters": {
                "body/recipient/groupId": "g-1", "body/recipient/channelId": "19:c@thread.tacv2"}}},
                "Compose": {"type": "Compose"}}
        }}});
        let f = flow_from(&answer).expect("flow");
        assert_eq!(f.trigger.as_deref(), Some("TeamsWebhookV2"));
        assert!(f.is_webhook());
        assert_eq!(f.action_count, 2);
        assert!(f.posts_to("g-1", "19:c@thread.tacv2"));
        // The summary, when there is one, wins.
        let mut listed = answer.clone();
        listed["properties"]["definitionSummary"] =
            json!({"triggers": [{"kind": "Button"}], "actions": [{}]});
        let f = flow_from(&listed).expect("flow");
        assert_eq!(f.trigger.as_deref(), Some("Button"));
        assert_eq!(f.action_count, 1);
    }

    #[test]
    fn a_webhook_link_is_read_from_the_answer_and_never_shown() {
        let answer = json!({"response": {"value": LINK, "method": "POST",
            "queries": {"sig": "TOPSECRETSIG123"}}});
        let l = WebhookLink::from_answer(&answer).expect("link");
        assert_eq!(l.expose(), LINK);
        assert_eq!(
            WebhookLink::from_answer(&json!({"value": LINK})),
            Some(l.clone())
        );
        assert_eq!(format!("{l:?}"), "WebhookLink(<hidden>)");
        assert!(!format!("{l:?}").contains("SECRET"));
        // Not a link, or not https: nothing to copy.
        assert_eq!(WebhookLink::from_answer(&json!({"response": {}})), None);
        assert_eq!(
            WebhookLink::from_answer(&json!({"value": "http://x.example/?sig=1"})),
            None
        );
    }

    #[test]
    fn a_callback_link_is_never_in_a_log_line() {
        // The request line (the app's `app write` log) and the reqlog label carry no signature.
        let w = callback_url_request("Default-1", "flow-1");
        assert!(!w.describe().contains("sig"));
        // A write that did carry one (a pre-signed URL) is logged without it.
        let mut signed = w.clone();
        signed.url = LINK.to_owned();
        let line = signed.describe();
        assert!(!line.contains("TOPSECRETSIG123"), "{line}");
        assert!(line.contains("sig=<hidden>") && line.contains("api-version=2016-06-01"));
        // A server's error text that repeats the link is masked and cut by `logsafe::text`.
        let said = logsafe::text(&format!("HTTP 400 for {LINK} please retry"));
        assert!(
            !said.contains("TOPSECRETSIG123") && !said.contains("sig="),
            "{said}"
        );
        // The Debug text of an error never holds the link, and neither does the link's own.
        assert!(!format!("{:?}", WebhookLink::new(LINK)).contains("TOPSECRETSIG123"));
    }

    #[test]
    fn a_definition_names_the_channels_the_flow_posts_to() {
        let flows = parse_flows(&json!({"value":[
            {"name":"w1","properties":{"displayName":"Webhook","state":"Started",
              "definitionSummary":{"triggers":[{"type":"Request","kind":"TeamsWebhookV2"}],"actions":[{}]},
              "definition":{"actions":{"Post_card":{"type":"OpenApiConnection","inputs":{"parameters":{
                  "poster":"Flow bot","location":"Channel",
                  "body/recipient/groupId":"G-1","body/recipient/channelId":"19:chan@thread.tacv2"}}}}}}},
            {"name":"w2","properties":{"displayName":"Nested","state":"Started",
              "definitionSummary":{"triggers":[{"type":"Recurrence"}],"actions":[]},
              "definition":{"actions":{"If":{"actions":{"Post":{"inputs":{"parameters":{
                  "body/recipient":{"groupId":"g-2","channelId":"19:other@thread.tacv2"}}}}}}}}}},
            {"name":"w3","properties":{"displayName":"No definition","state":"Stopped"}}]}));
        assert!(
            flows[0].posts_to("g-1", "19:CHAN@thread.tacv2"),
            "case does not matter"
        );
        assert!(!flows[0].posts_to("g-1", "19:other@thread.tacv2"));
        assert!(flows[1].posts_to("G-2", "19:other@thread.tacv2"));
        assert!(flows[2].targets.is_empty() && !flows[2].posts_to("g-1", "x"));
        assert!(flows[0].is_webhook() && !flows[1].is_webhook());
    }

    #[test]
    fn webhook_triggers_are_the_teams_webhook_kinds_and_http() {
        let f = |trigger: &str| Flow {
            id: "f".into(),
            display_name: String::new(),
            state: "Started".into(),
            created_ms: None,
            modified_ms: None,
            trigger: Some(trigger.into()),
            action_count: 0,
            targets: Vec::new(),
            aliases: Vec::new(),
        };
        for kind in ["TeamsWebhook", "TeamsWebhookV2", "Http"] {
            assert!(f(kind).is_webhook(), "{kind}");
        }
        for kind in [
            "Button",
            "Request",
            "Recurrence",
            "OpenApiConnectionWebhook",
        ] {
            assert!(!f(kind).is_webhook(), "{kind}");
        }
    }

    fn bare(id: &str, targets: Vec<FlowTarget>) -> Flow {
        Flow {
            id: id.into(),
            display_name: id.into(),
            state: "Started".into(),
            created_ms: None,
            modified_ms: None,
            trigger: None,
            action_count: 0,
            targets,
            aliases: Vec::new(),
        }
    }

    fn to(g: &str, c: &str) -> Vec<FlowTarget> {
        vec![FlowTarget {
            group_id: g.into(),
            channel_id: c.into(),
        }]
    }

    #[test]
    fn the_channel_filter_is_judged_by_the_definitions_then_by_the_count() {
        let all = [bare("a", vec![]), bare("b", vec![]), bare("c", vec![])];
        // The server ignored the filter but sent the definitions: the app filters.
        let scoped = [
            bare("a", to("g", "c1")),
            bare("b", to("g", "c2")),
            bare("c", vec![]),
        ];
        assert_eq!(
            channel_flow_ids(&all, &scoped, "g", "c1"),
            Some(vec!["a".to_owned()])
        );
        // No definitions, but fewer flows than the whole list: the server filtered.
        let scoped = [bare("b", vec![])];
        assert_eq!(
            channel_flow_ids(&all, &scoped, "g", "c1"),
            Some(vec!["b".to_owned()])
        );
        // Nothing posts there.
        assert_eq!(channel_flow_ids(&all, &[], "g", "c1"), Some(vec![]));
        // No definitions and as many flows as the list: it cannot be told.
        assert_eq!(channel_flow_ids(&all, &all, "g", "c1"), None);
    }

    #[test]
    fn a_flow_is_known_by_the_last_segment_of_its_id_whatever_the_case() {
        let path = "/providers/Microsoft.ProcessSimple/environments/Default-1/flows/AB12-cd34";
        assert_eq!(flow_name(path), "AB12-cd34", "the name keeps its case");
        assert_eq!(flow_key(path), "ab12-cd34");
        assert_eq!(flow_key("ab12-CD34"), "ab12-cd34");
        assert_eq!(
            flow_key("flows/ab12-cd34/"),
            "ab12-cd34",
            "a trailing slash"
        );
        assert_eq!(flow_name("ab12-cd34"), "ab12-cd34");
        let mut f = bare("x", vec![]);
        f.id = path.into();
        assert_eq!(f.key(), flow_key("AB12-CD34"));
    }

    #[test]
    fn a_flow_keeps_the_other_ids_the_answer_gives_it() {
        let flows = parse_flows(&json!({"value":[
            {"name":"WF-Entity-1",
             "id":"/providers/Microsoft.ProcessSimple/environments/Default-1/flows/AB12-cd34",
             "properties":{"displayName":"Alerts","workflowEntityId":"wf-entity-1"}},
            {"name":"plain-2","properties":{"displayName":"Plain"}}]}));
        assert_eq!(flows[0].id, "WF-Entity-1", "the id is still the name");
        assert_eq!(flows[0].keys(), ["wf-entity-1", "ab12-cd34"]);
        assert_eq!(flows[1].keys(), ["plain-2"]);
    }

    #[test]
    fn the_channel_filter_is_the_odata_filter_of_the_teams_client() {
        let f = channel_filter("G-1", "19:o'brien@thread.tacv2");
        assert_eq!(
            f,
            "&$filter=operations/any(operation: operation/teams.groupId eq 'G-1' and operation/teams.channelId eq '19:o''brien@thread.tacv2')&$expand=definition"
        );
    }

    #[test]
    fn urls_carry_the_api_version() {
        assert_eq!(
            url(
                &["environments", "Default-1", "flows", "f 1", "runs"],
                "&$top=5"
            ),
            "https://api.flow.microsoft.com/providers/Microsoft.ProcessSimple/environments/Default-1/flows/f%201/runs?api-version=2016-11-01&$top=5"
        );
    }
}
