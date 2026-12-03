//! What a button of a bot's card sends back, and what the bot answers (plan S3.6, polls and
//! approvals).
//!
//! The web client posts the button to the bot as an invoke (`POST .../v1/agents/28:<bot>/invoke`,
//! see `apps::bots::card_invoke`). The shape of `name` and `value` follows what Rusty Teams (MIT)
//! reads from the web client and the Bot Framework: an `Action.Execute` is the
//! `adaptiveCard/action` invoke; an `Action.Submit` is a `messageback` invoke, unless its
//! `msteams` settings ask for `task/fetch` or for another invoke. Not verified against a live
//! bot: the names and shapes below are those of the references.

use serde_json::{Map, Value, json};

const TEAMS_KEY: &str = "msteams";
const TASK_FETCH: &str = "task/fetch";

/// An invoke to send: its `name` and `value`.
#[derive(Debug, Clone, PartialEq)]
pub struct Payload {
    pub name: String,
    pub value: Value,
}

/// What the bot answered.
#[derive(Debug, Clone, PartialEq)]
pub enum Answer {
    /// Nothing: the bot did its work on its own (it usually updates the message).
    Empty,
    /// The card now showing: the message is refreshed with it.
    Card(Value),
    /// A line for the user.
    Message(String),
    /// A task module to open: the `task` object, to be read by `apps::bots::parse_task_response`.
    Task(Value),
    Failed {
        status: u16,
        message: String,
    },
}

fn s<'a>(v: &'a Value, k: &str) -> &'a str {
    v.get(k).and_then(Value::as_str).unwrap_or_default()
}

/// `data` with the card's input values in it (the inputs win), as an object.
fn merged(data: Option<&Value>, inputs: &Map<String, Value>) -> Value {
    let mut out = match data {
        Some(Value::Object(m)) => m.clone(),
        _ => Map::new(),
    };
    out.extend(inputs.iter().map(|(k, v)| (k.clone(), v.clone())));
    Value::Object(out)
}

/// The invoke a button sends, given the values of the card's inputs. `None` for any action
/// other than `Action.Submit` and `Action.Execute`. An action with `associatedInputs: "none"`
/// sends no input values.
pub fn payload(action: &Value, inputs: &Map<String, Value>) -> Option<Payload> {
    let none = Map::new();
    let inputs = if s(action, "associatedInputs").eq_ignore_ascii_case("none") {
        &none
    } else {
        inputs
    };
    match s(action, "type") {
        "Action.Execute" => {
            let mut a = Map::new();
            a.insert("type".into(), json!("Action.Execute"));
            if let Some(id) = action.get("id").filter(|id| id.is_string()) {
                a.insert("id".into(), id.clone());
            }
            a.insert("verb".into(), json!(s(action, "verb")));
            a.insert("data".into(), merged(action.get("data"), inputs));
            Some(Payload {
                name: "adaptiveCard/action".into(),
                value: json!({"action": a, "trigger": "manual"}),
            })
        }
        "Action.Submit" => Some(submit_payload(action.get("data"), inputs)),
        _ => None,
    }
}

fn submit_payload(data: Option<&Value>, inputs: &Map<String, Value>) -> Payload {
    let settings = data.and_then(|d| d.get(TEAMS_KEY));
    let kind = settings.map(|t| s(t, "type")).unwrap_or_default();
    let mut all = merged(data, inputs);
    if let Some(m) = all.as_object_mut() {
        m.remove(TEAMS_KEY);
    }
    if kind == TASK_FETCH {
        all["type"] = json!(TASK_FETCH);
        return Payload {
            name: TASK_FETCH.into(),
            value: json!({"data": all, "context": {"theme": "default"}}),
        };
    }
    if kind.eq_ignore_ascii_case("invoke")
        && let Some(v) = settings.and_then(|t| t.get("value"))
        && !s(v, "type").is_empty()
    {
        return Payload {
            name: s(v, "type").to_owned(),
            value: v.clone(),
        };
    }
    let message_back =
        kind.eq_ignore_ascii_case("messageBack") || kind.eq_ignore_ascii_case("imBack");
    let value = match settings.and_then(|t| t.get("value")) {
        // The button's own value, unless the user filled in inputs: those are what it sends.
        Some(v) if message_back && inputs.is_empty() => v.clone(),
        _ => all,
    };
    Payload {
        name: "messageback".into(),
        value,
    }
}

/// Parses the invoke answer. A card answers as `{"type": "application/vnd.microsoft.card.adaptive",
/// "value": card}`, a line as `{"type": "application/vnd.microsoft.activity.message", ...}`, a
/// task module as `{"task": {...}}`; `statusCode` 400 or more is a refusal.
pub fn parse_answer(body: &Value) -> Answer {
    let Some(o) = body.as_object() else {
        return Answer::Empty;
    };
    if let Some(task) = o.get("task") {
        return Answer::Task(task.clone());
    }
    let value = o.get("value");
    let text = |v: Option<&Value>| match v {
        Some(Value::String(t)) => t.clone(),
        Some(Value::Null) | None => String::new(),
        Some(other) => other.to_string(),
    };
    if let Some(status) = o
        .get("statusCode")
        .and_then(Value::as_u64)
        .filter(|c| *c >= 400)
    {
        return Answer::Failed {
            status: status as u16,
            message: text(value),
        };
    }
    match s(body, "type") {
        "application/vnd.microsoft.card.adaptive" => match value {
            Some(card) if card.is_object() => Answer::Card(card.clone()),
            Some(Value::String(t)) => serde_json::from_str(t).map_or(Answer::Empty, Answer::Card),
            _ => Answer::Empty,
        },
        "application/vnd.microsoft.activity.message" => Answer::Message(text(value)),
        _ => Answer::Empty,
    }
}

/// `attachments` (the message's card list) with the adaptive card replaced by `card`: the
/// first adaptive attachment takes it. `None` when the list has no adaptive card.
pub fn with_card(attachments: &Value, card: &Value) -> Option<Value> {
    let mut list = attachments.as_array()?.clone();
    let slot = list.iter_mut().find(|a| {
        let t = s(a, "contentType");
        t == "application/vnd.microsoft.card.adaptive" || t.ends_with(".card.adaptive")
    })?;
    slot["content"] = card.clone();
    Some(Value::Array(list))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn inputs(pairs: &[(&str, &str)]) -> Map<String, Value> {
        pairs.iter().map(|(k, v)| ((*k).into(), json!(v))).collect()
    }

    #[test]
    fn execute_is_the_adaptive_card_action_with_the_inputs_in_its_data() {
        let action = json!({"type": "Action.Execute", "id": "v1", "verb": "vote",
            "data": {"poll": "p1", "choice": "old"}});
        let p = payload(&action, &inputs(&[("choice", "b,c")])).unwrap();
        assert_eq!(p.name, "adaptiveCard/action");
        assert_eq!(
            p.value,
            json!({"action": {"type": "Action.Execute", "id": "v1", "verb": "vote",
                "data": {"poll": "p1", "choice": "b,c"}}, "trigger": "manual"})
        );
    }

    #[test]
    fn associated_inputs_none_sends_no_values() {
        let action =
            json!({"type": "Action.Execute", "verb": "refresh", "associatedInputs": "none"});
        let p = payload(&action, &inputs(&[("choice", "a")])).unwrap();
        assert_eq!(p.value["action"]["data"], json!({}));
        assert!(p.value["action"].get("id").is_none());
    }

    #[test]
    fn submit_is_a_messageback_with_its_data_and_the_inputs() {
        let action = json!({"type": "Action.Submit", "title": "Approve",
            "data": {"decision": "approve", "request": "r9"}});
        let p = payload(&action, &inputs(&[("comment", "ok")])).unwrap();
        assert_eq!(p.name, "messageback");
        assert_eq!(
            p.value,
            json!({"decision": "approve", "request": "r9", "comment": "ok"})
        );
    }

    #[test]
    fn submit_with_msteams_settings_picks_the_invoke() {
        let fetch = json!({"type": "Action.Submit", "data": {"id": "details", "msteams": {"type": "task/fetch"}}});
        let p = payload(&fetch, &Map::new()).unwrap();
        assert_eq!(p.name, "task/fetch");
        assert_eq!(
            p.value,
            json!({"data": {"id": "details", "type": "task/fetch"}, "context": {"theme": "default"}})
        );

        let invoke = json!({"type": "Action.Submit", "data": {"msteams": {
            "type": "invoke", "value": {"type": "custom/act", "x": 1}}}});
        let p = payload(&invoke, &Map::new()).unwrap();
        assert_eq!(p.name, "custom/act");
        assert_eq!(p.value, json!({"type": "custom/act", "x": 1}));

        let back = json!({"type": "Action.Submit", "data": {"msteams": {
            "type": "messageBack", "value": {"a": 1}, "text": "hi"}}});
        let p = payload(&back, &Map::new()).unwrap();
        assert_eq!((p.name.as_str(), p.value), ("messageback", json!({"a": 1})));
        let p = payload(&back, &inputs(&[("note", "n")])).unwrap();
        assert_eq!(
            p.value,
            json!({"note": "n"}),
            "the inputs are what it sends"
        );
    }

    #[test]
    fn other_actions_send_nothing() {
        assert!(
            payload(
                &json!({"type": "Action.OpenUrl", "url": "https://x"}),
                &Map::new()
            )
            .is_none()
        );
        assert!(payload(&json!({}), &Map::new()).is_none());
    }

    #[test]
    fn answers_are_cards_lines_tasks_refusals_or_nothing() {
        let card = json!({"type": "AdaptiveCard", "body": []});
        assert_eq!(
            parse_answer(&json!({"statusCode": 200,
                "type": "application/vnd.microsoft.card.adaptive", "value": card})),
            Answer::Card(card.clone())
        );
        assert_eq!(
            parse_answer(&json!({"statusCode": 200,
                "type": "application/vnd.microsoft.card.adaptive", "value": card.to_string()})),
            Answer::Card(card)
        );
        assert_eq!(
            parse_answer(
                &json!({"type": "application/vnd.microsoft.activity.message",
                "value": "Vote recorded"})
            ),
            Answer::Message("Vote recorded".into())
        );
        assert_eq!(
            parse_answer(&json!({"task": {"type": "message", "value": "x"}})),
            Answer::Task(json!({"type": "message", "value": "x"}))
        );
        assert_eq!(
            parse_answer(&json!({"statusCode": 403, "value": "Not allowed"})),
            Answer::Failed {
                status: 403,
                message: "Not allowed".into()
            }
        );
        assert_eq!(parse_answer(&Value::Null), Answer::Empty);
        assert_eq!(parse_answer(&json!({})), Answer::Empty);
    }

    #[test]
    fn a_new_card_replaces_the_first_adaptive_one() {
        let list = json!([
            {"contentType": "application/vnd.microsoft.card.hero", "content": {"title": "h"}},
            {"contentType": "application/vnd.microsoft.card.adaptive", "appId": "a", "content": {"v": 1}},
        ]);
        let out = with_card(&list, &json!({"v": 2})).unwrap();
        assert_eq!(out[0]["content"]["title"], "h");
        assert_eq!(out[1]["content"], json!({"v": 2}));
        assert_eq!(out[1]["appId"], "a", "the rest of the entry stays");
        assert!(with_card(&json!([{"contentType": "x"}]), &json!({})).is_none());
    }
}
