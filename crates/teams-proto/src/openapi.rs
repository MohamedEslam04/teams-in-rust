//! The OpenAPI 3.1 reference of the internal endpoints: the endpoint registry
//! (`crate::endpoints`) plus the baselines (`crate::drift::Baseline`) become one JSON document.
//!
//! `api/openapi.json` is the committed output. `tests/openapi.rs` builds it from the embedded
//! baselines and fails when the file differs, and `ironteams-cli drift export` builds it from the
//! baseline files it just wrote.
//!
//! The output is deterministic: no dates, no hash-map order, every object's keys sorted.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use serde_json::{Map, Value, json};

use crate::drift::shape::ANY_KEY;
use crate::drift::{Baseline, Shape, ValueKind};
use crate::endpoints::{Endpoint, EndpointSpec};

/// Where Microsoft describes Graph, which this reference leaves out.
const GRAPH_METADATA: &str = "https://github.com/microsoftgraph/msgraph-metadata";

/// The JSON Schema type name of a kind.
fn json_type(kind: ValueKind) -> &'static str {
    match kind {
        ValueKind::Null => "null",
        ValueKind::Bool => "boolean",
        ValueKind::Number => "number",
        ValueKind::String => "string",
        ValueKind::Array => "array",
        ValueKind::Object => "object",
    }
}

/// The response schema of a baseline node: kinds become `type`, an array's item node `items`,
/// each field a property (`always` fields are `required`) and the collapsed `<key>` field
/// `additionalProperties`.
fn schema(node: &Shape) -> Value {
    let mut out = Map::new();
    let types: Vec<&str> = node.kinds.iter().map(json_type).collect();
    match types.as_slice() {
        [] => {}
        [one] => {
            out.insert("type".into(), json!(one));
        }
        many => {
            out.insert("type".into(), json!(many));
        }
    }
    if let Some(items) = &node.items {
        out.insert("items".into(), schema(items));
    }
    let mut properties = Map::new();
    let mut required = Vec::new();
    for (name, field) in &node.fields {
        if name == ANY_KEY {
            out.insert("additionalProperties".into(), schema(&field.shape));
        } else {
            properties.insert(name.clone(), schema(&field.shape));
            if field.always() {
                required.push(name.clone());
            }
        }
    }
    if !properties.is_empty() {
        out.insert("properties".into(), Value::Object(properties));
    }
    if !required.is_empty() {
        out.insert("required".into(), json!(required));
    }
    Value::Object(out)
}

/// The names between `open` and `close` in `text`, in order (`<region>` or `{conversation}`).
fn placeholders(text: &str, open: char, close: char) -> Vec<String> {
    let mut out = Vec::new();
    let mut rest = text;
    while let Some(start) = rest.find(open) {
        let Some(len) = rest[start..].find(close) else {
            break;
        };
        out.push(rest[start + 1..start + len].to_owned());
        rest = &rest[start + len + 1..];
    }
    out
}

/// The default of a server variable: something a reader can recognise as a placeholder.
fn variable_default(name: &str) -> &'static str {
    match name {
        "region" => "amer",
        "tenant" => "contoso",
        _ => "example",
    }
}

/// A server of an operation. A `<region>` part of the host becomes the server variable `{region}`.
fn server(host: &str) -> Value {
    let mut url = String::from("https://");
    let mut variables = Map::new();
    let mut rest = host;
    while let Some(start) = rest.find('<') {
        let Some(len) = rest[start..].find('>') else {
            break;
        };
        let name = &rest[start + 1..start + len];
        url.push_str(&rest[..start]);
        url.push('{');
        url.push_str(name);
        url.push('}');
        variables.insert(
            name.to_owned(),
            json!({
                "default": variable_default(name),
                "description": format!("The {name} part of the host."),
            }),
        );
        rest = &rest[start + len + 1..];
    }
    url.push_str(rest);
    let mut out = Map::new();
    out.insert("url".into(), Value::String(url));
    if !variables.is_empty() {
        out.insert("variables".into(), Value::Object(variables));
    }
    Value::Object(out)
}

/// The link to a section of the protocol notes. A `doc` is `file.md#anchor`, or a bare anchor in
/// `protocol.md`.
fn doc_url(doc: &str) -> String {
    let repository = env!("CARGO_PKG_REPOSITORY").trim_end_matches('/');
    let repository = repository.trim_end_matches(".git");
    let (file, anchor) = doc.split_once('#').unwrap_or(("protocol.md", doc));
    format!("{repository}/blob/dev/docs/{file}#{anchor}")
}

/// `conversation_list` is in the area `conversation`.
fn area(spec: &EndpointSpec) -> &str {
    spec.id.split('_').next().unwrap_or(spec.id)
}

/// `chat list` for `chat_list`.
fn summary(spec: &EndpointSpec) -> String {
    let mut text = spec.id.replace('_', " ");
    if let Some(first) = text.get_mut(..1) {
        first.make_ascii_uppercase();
    }
    text
}

/// The operation of one endpoint. `baseline` is its committed baseline, if any.
fn operation(spec: &EndpointSpec, baseline: Option<&Baseline>) -> Value {
    let mut op = Map::new();
    op.insert("operationId".into(), json!(spec.id));
    op.insert("summary".into(), json!(summary(spec)));
    op.insert("tags".into(), json!([area(spec)]));
    op.insert(
        "servers".into(),
        Value::Array(spec.hosts.iter().map(|h| server(h)).collect()),
    );
    let parameters: Vec<Value> = placeholders(spec.path, '{', '}')
        .into_iter()
        .map(|name| {
            json!({
                "name": name,
                "in": "path",
                "required": true,
                "description": format!("The {name} part of the path."),
                "schema": {"type": "string"},
            })
        })
        .collect();
    if !parameters.is_empty() {
        op.insert("parameters".into(), Value::Array(parameters));
    }

    let (description, body) = match baseline {
        Some(b) => (
            "The observed shape of a successful answer.",
            schema(&b.shape),
        ),
        None => (
            "A successful answer. Its shape has not been observed yet.",
            json!({}),
        ),
    };
    op.insert(
        "responses".into(),
        json!({
            "200": {
                "description": description,
                "content": {"application/json": {"schema": body}},
            }
        }),
    );
    op.insert("x-observed".into(), json!(baseline.is_some()));
    if let Some(b) = baseline {
        op.insert("x-first-observed".into(), json!(b.first_observed));
    }
    if !spec.reads.is_empty() {
        op.insert("x-reads".into(), json!(spec.reads));
    }
    if !spec.parser.is_empty() {
        op.insert("x-parser".into(), json!(spec.parser));
    }
    if !spec.enums.is_empty() {
        let enums: Map<String, Value> = spec
            .enums
            .iter()
            .map(|(path, values)| ((*path).to_owned(), json!(values)))
            .collect();
        op.insert("x-enums".into(), Value::Object(enums));
    }
    if let Some(doc) = spec.doc {
        op.insert(
            "externalDocs".into(),
            json!({
                "description": "IronTeams protocol notes",
                "url": doc_url(doc),
            }),
        );
    }
    Value::Object(op)
}

/// The whole document, before key sorting. `baselines` are the baseline files to describe the
/// answers with: an endpoint with none has `x-observed: false` and an empty response schema.
pub fn document(baselines: &[Baseline]) -> Value {
    let by_id: HashMap<&str, &Baseline> =
        baselines.iter().map(|b| (b.endpoint.as_str(), b)).collect();
    let mut paths: BTreeMap<&str, Map<String, Value>> = BTreeMap::new();
    let mut tags = BTreeSet::new();
    for endpoint in Endpoint::ALL {
        let spec = endpoint.spec().expect("a declared endpoint has a spec");
        tags.insert(area(spec).to_owned());
        let method = spec.method.as_str().to_ascii_lowercase();
        let previous = paths
            .entry(spec.path)
            .or_default()
            .insert(method, operation(spec, by_id.get(spec.id).copied()));
        assert!(
            previous.is_none(),
            "{}: another endpoint is {} {} too",
            spec.id,
            spec.method.as_str(),
            spec.path
        );
    }
    let paths: Map<String, Value> = paths
        .into_iter()
        .map(|(path, item)| (path.to_owned(), Value::Object(item)))
        .collect();
    let tags: Vec<Value> = tags.into_iter().map(|name| json!({"name": name})).collect();
    json!({
        "openapi": "3.1.0",
        "info": {
            "title": "IronTeams: the internal Microsoft Teams API as observed",
            "version": "1",
            "summary": "What IronTeams knows about the answers of the internal Teams endpoints it calls.",
            "description": "Microsoft does not document these endpoints and can change them at any time. \
    This file is generated from the endpoint registry (crates/teams-proto/src/endpoints.rs) and the \
    baselines in api/baselines/, which are merged from real responses and hold no values. An operation \
    with x-observed false has no baseline yet. x-reads lists the fields IronTeams reads; x-enums the \
    values it knows for a field. Microsoft Graph calls are not described here: Microsoft publishes them \
    in microsoftgraph/msgraph-metadata.",
        },
        "externalDocs": {
            "description": "Microsoft Graph is described by Microsoft",
            "url": GRAPH_METADATA,
        },
        "tags": tags,
        "paths": paths,
    })
}

/// The same value with every object's keys in sorted order (whatever order `serde_json`'s map
/// keeps: a `BTreeMap` sorts by itself, an index map keeps the order of insertion).
fn sorted(value: Value) -> Value {
    match value {
        Value::Object(map) => {
            let mut pairs: Vec<(String, Value)> = map.into_iter().collect();
            pairs.sort_by(|a, b| a.0.cmp(&b.0));
            Value::Object(pairs.into_iter().map(|(k, v)| (k, sorted(v))).collect())
        }
        Value::Array(items) => Value::Array(items.into_iter().map(sorted).collect()),
        other => other,
    }
}

/// The text of `api/openapi.json`: pretty JSON, sorted keys, a trailing newline.
pub fn render(baselines: &[Baseline]) -> String {
    let mut text =
        serde_json::to_string_pretty(&sorted(document(baselines))).expect("the document is JSON");
    text.push('\n');
    text
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::drift::baselines;

    #[test]
    fn every_endpoint_is_one_operation() {
        let doc = document(&baselines::all());
        let mut ids = BTreeSet::new();
        for (path, item) in doc["paths"].as_object().expect("paths") {
            for (method, op) in item.as_object().expect("a path item") {
                assert!(
                    ["get", "post", "put", "patch", "delete"].contains(&method.as_str()),
                    "{path}: method {method}"
                );
                let id = op["operationId"].as_str().expect("operationId");
                assert!(ids.insert(id.to_owned()), "{id} appears twice");
                // Every `{x}` of the path is a declared path parameter.
                let declared: BTreeSet<&str> = op["parameters"]
                    .as_array()
                    .map(|p| p.iter().filter_map(|p| p["name"].as_str()).collect())
                    .unwrap_or_default();
                for name in placeholders(path, '{', '}') {
                    assert!(declared.contains(name.as_str()), "{id}: {name} undeclared");
                }
                assert!(op["servers"].as_array().is_some_and(|s| !s.is_empty()));
                assert!(op["x-observed"].is_boolean());
            }
        }
        assert_eq!(ids.len(), Endpoint::ALL.len());
    }

    #[test]
    fn a_shape_becomes_a_schema() {
        // `Shape::of` makes every field of the one value `always`.
        let mut shape = Shape::of(&json!({
            "id": "a",
            "count": 1,
            "items": [{"x": null}],
            "members": {"8:orgid:2f0d4b7e-8a7c-4c1e-9d1a-3b5c6d7e8f90": {"role": "admin"}},
        }));
        shape.merge(&Shape::of(&json!({"id": null, "count": 2})));
        let s = schema(&shape);
        assert_eq!(s["type"], "object");
        assert_eq!(s["properties"]["id"]["type"], json!(["null", "string"]));
        assert_eq!(s["properties"]["count"]["type"], "number");
        assert_eq!(s["properties"]["items"]["type"], "array");
        assert_eq!(s["properties"]["items"]["items"]["type"], "object");
        // `items` and `members` were missing from the second response, so they are not required.
        assert_eq!(s["required"], json!(["count", "id"]));
        let members = &s["properties"]["members"];
        assert_eq!(
            members["additionalProperties"]["properties"]["role"]["type"],
            "string"
        );
        assert!(members.get("properties").is_none());
    }

    #[test]
    fn hosts_become_servers_and_paths_parameters() {
        assert_eq!(
            server("<region>.ng.msg.teams.microsoft.com"),
            json!({
                "url": "https://{region}.ng.msg.teams.microsoft.com",
                "variables": {"region": {
                    "default": "amer",
                    "description": "The region part of the host.",
                }},
            })
        );
        assert_eq!(
            server("msgapi.teams.live.com"),
            json!({"url": "https://msgapi.teams.live.com"})
        );
        assert_eq!(
            placeholders(
                "/api/mt/{region}/beta/usersettings/{user}/delegate",
                '{',
                '}'
            ),
            ["region", "user"]
        );
        assert_eq!(
            summary(Endpoint::ALL[0].spec().unwrap()),
            "Conversation list"
        );
        assert_eq!(
            doc_url("protocol.md#chat-service"),
            "https://github.com/MohamedEslam04/teams-in-rust/blob/dev/docs/protocol.md#chat-service"
        );
        assert_eq!(doc_url("trouter"), doc_url("protocol.md#trouter"));
    }

    #[test]
    fn x_parser_is_emitted_only_for_endpoints_that_list_parser_files() {
        let doc = document(&[]);
        let mut with = 0;
        for item in doc["paths"].as_object().expect("paths").values() {
            for op in item.as_object().expect("a path item").values() {
                let id = op["operationId"].as_str().expect("operationId");
                let spec = Endpoint::ALL
                    .iter()
                    .filter_map(|e| e.spec())
                    .find(|s| s.id == id)
                    .expect("a declared endpoint");
                if spec.parser.is_empty() {
                    assert!(op.get("x-parser").is_none(), "{id}");
                } else {
                    assert_eq!(op["x-parser"], json!(spec.parser), "{id}");
                    with += 1;
                }
            }
        }
        assert!(with > 0);
    }

    #[test]
    fn an_endpoint_without_a_baseline_is_not_observed() {
        let doc = document(&[]);
        let op = &doc["paths"]["/v1/users/ME/conversations"]["get"];
        assert_eq!(op["x-observed"], json!(false));
        assert!(op.get("x-first-observed").is_none());
    }
}
