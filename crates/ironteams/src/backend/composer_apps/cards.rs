//! Buttons and inputs of app cards (plan S3.6): the cards in messages, such as a poll's vote button
//! or an approval's Approve and Reject, and the card form of an action command's task module.
//!
//! A card's inputs keep their values here (the card is drawn again from them, never from the
//! stored message), a choice or toggle click redraws the card, typing does not. A button with
//! `Action.Submit` or `Action.Execute` goes to the bot that sent the card as an invoke
//! (`teams_proto::card_invoke::payload`, `apps::bots::card_invoke`). The bot's answer is
//! shown: a new card replaces the one in the message for as long as the stored message has not
//! changed, a line becomes a notice, and the newest page is read again so a bot that edits the
//! message shows its edit. The card form of a task module (`task.value.card`) is drawn in the
//! picker; its submit button sends the values as the task module's result
//! (`Engine::composer_task_submitted`). Not verified live: the invoke names and shapes follow the
//! references (see `card_invoke`), no bot was asked.

use super::{CONTEXT, fixtures, notes_free};
use crate::backend::Engine;
use crate::lists_data::CardRowData;
use app_store::bots::{self, CardInvoke, Extension, ExtensionCommand, PlaceApp, TaskOutcome};
use serde_json::{Map, Value, json};
use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;
use teams_proto::card_invoke::{self, Answer};
use teams_proto::chat_card::{Input, Kind, Row, rows_for_attachments};

/// What a card callback carries instead of a message id when it is the card form's.
pub(super) const FORM_KEY: &str = "task";
/// Messages whose typed values, or answered cards, are kept.
const KEEP: usize = 64;
/// When the newest page is read again after a card button, to show what the bot did.
const REFRESH_AFTER: [Duration; 2] = [Duration::from_millis(1500), Duration::from_millis(5000)];

/// The command that opened a card form or a preview, and the chat it was for.
#[derive(Clone)]
pub(super) struct Origin {
    pub app: PlaceApp,
    pub ext: Extension,
    pub cmd: ExtensionCommand,
    pub conv: String,
}

/// An open card form.
pub(super) struct Form {
    pub origin: Origin,
    pub title: String,
    /// The form's card as a one-attachment list, which the rows are made from.
    pub attachments: Value,
    /// Input values by id; an input not in here holds its starting value.
    pub values: HashMap<String, String>,
}

/// A `botMessagePreview` answer waiting for Send or Edit.
pub(super) struct Preview {
    pub origin: Origin,
    pub title: String,
    /// The previewed activity, as the bot sent it.
    pub activity: Value,
}

/// What the user changed in the card of a message.
#[derive(Default)]
pub(in crate::backend) struct Changes {
    /// The card list a bot answered with, in place of the stored one.
    pub attachments: Option<Value>,
    pub values: HashMap<String, String>,
}

/// The first eight characters of an id, for the log.
pub(super) fn short(id: &str) -> &str {
    id.get(..8).unwrap_or(id)
}

/// The values of every input of a card as the invoke carries them: the value held, else the
/// starting one.
fn input_values(rows: &[Row], held: &HashMap<String, String>) -> Map<String, Value> {
    inputs_of(rows)
        .map(|i| {
            let v = held.get(&i.id).unwrap_or(&i.value);
            (i.id.clone(), Value::String(v.clone()))
        })
        .collect()
}

fn inputs_of(rows: &[Row]) -> impl Iterator<Item = &Input> {
    rows.iter()
        .filter(|r| r.kind == Kind::Input)
        .filter_map(|r| r.input.as_ref())
}

/// The label of the first required input that holds nothing.
fn missing(rows: &[Row], held: &HashMap<String, String>) -> Option<String> {
    inputs_of(rows)
        .filter(|i| i.required)
        .find(|i| held.get(&i.id).unwrap_or(&i.value).trim().is_empty())
        .map(|i| {
            if i.label.is_empty() {
                i.id.clone()
            } else {
                i.label.clone()
            }
        })
}

/// An action to send and the card's inputs: what the button of row `row` is.
fn button_action(rows: &[Row], row: usize, button: usize) -> Option<&Value> {
    rows.get(row)?.buttons.get(button)?.action.as_ref()
}

/// `associatedInputs: "none"` asks for no check of the inputs.
fn checks_inputs(action: &Value) -> bool {
    !action["associatedInputs"]
        .as_str()
        .is_some_and(|a| a.eq_ignore_ascii_case("none"))
}

impl Engine {
    /// What the user did to the card of message `id`, whose stored card list is `stored`.
    pub(in crate::backend) fn card_changes(&self, id: &str, stored: &str) -> Changes {
        let s = self.composer_apps.lock().unwrap();
        Changes {
            attachments: s
                .answered
                .get(id)
                .filter(|(base, _)| base == stored)
                .map(|(_, a)| a.clone()),
            values: s.typed.get(id).cloned().unwrap_or_default(),
        }
    }

    /// The rows of the open card form, drawn with the values it holds.
    pub(super) fn form_rows(
        self: &Arc<Self>,
        attachments: &Value,
        values: &HashMap<String, String>,
    ) -> Vec<CardRowData> {
        rows_for_attachments(attachments, "")
            .into_iter()
            .map(|r| self.card_row(r, true, values))
            .collect()
    }

    /// Opens the card form of a task module in the picker.
    pub(super) fn ca_open_form(&self, origin: Origin, title: String, card: Value) {
        let attachments = json!([{
            "contentType": "application/vnd.microsoft.card.adaptive",
            "content": card,
        }]);
        let mut s = self.composer_apps.lock().unwrap();
        s.preview = None;
        s.form = Some(Form {
            origin,
            title,
            attachments,
            values: HashMap::new(),
        });
    }

    /// The card list shown under `key` (the form's, or message `id`'s) and the values its
    /// inputs hold.
    fn shown(&self, key: &str) -> Option<(Value, HashMap<String, String>)> {
        if key == FORM_KEY {
            let s = self.composer_apps.lock().unwrap();
            let f = s.form.as_ref()?;
            return Some((f.attachments.clone(), f.values.clone()));
        }
        let (_, stored, attachments) = self.stored_card(key)?;
        let changes = self.card_changes(key, &stored);
        Some((changes.attachments.unwrap_or(attachments), changes.values))
    }

    /// Message `id`, its stored card list as text, and as JSON.
    fn stored_card(&self, id: &str) -> Option<(store::MessageRow, String, Value)> {
        let row = self.store.lock().unwrap().message(id).ok().flatten()?;
        let props: Value = serde_json::from_str(&row.reactions_json).ok()?;
        let raw = props.get("c")?.as_str()?.to_owned();
        let attachments = serde_json::from_str(&raw).ok()?;
        Some((row, raw, attachments))
    }

    fn set_value(&self, key: &str, id: &str, value: String) {
        let mut s = self.composer_apps.lock().unwrap();
        if key == FORM_KEY {
            if let Some(f) = s.form.as_mut() {
                f.values.insert(id.to_owned(), value);
            }
            return;
        }
        if s.typed.len() >= KEEP && !s.typed.contains_key(key) {
            s.typed.clear();
        }
        s.typed
            .entry(key.to_owned())
            .or_default()
            .insert(id.to_owned(), value);
    }

    /// Text typed in an input: kept, nothing is drawn again.
    pub(super) fn card_typed(&self, key: &str, id: &str, value: String) {
        self.set_value(key, id, value);
    }

    /// Choice `index` of input `id` was clicked: the value changes and the card is drawn again.
    pub(super) fn card_pick(self: &Arc<Self>, key: &str, id: &str, index: usize) {
        let Some((attachments, values)) = self.shown(key) else {
            return;
        };
        let rows = rows_for_attachments(&attachments, "");
        let Some(input) = inputs_of(&rows).find(|i| i.id == id) else {
            return;
        };
        let current = values.get(id).unwrap_or(&input.value);
        let value = input.picked(current, index);
        self.set_value(key, id, value);
        if key == FORM_KEY {
            self.ca_push();
        } else {
            self.mark(|d| d.messages = true);
        }
    }

    /// Button `button` of row `row` of the card was clicked.
    pub(super) async fn card_act(self: &Arc<Self>, key: &str, row: usize, button: usize) {
        let Some((attachments, values)) = self.shown(key) else {
            return;
        };
        let rows = rows_for_attachments(&attachments, "");
        let Some(action) = button_action(&rows, row, button) else {
            return;
        };
        if checks_inputs(action)
            && let Some(label) = missing(&rows, &values)
        {
            self.card_notice(key, format!("{label} is required."));
            return;
        }
        let inputs = input_values(&rows, &values);
        let Some(payload) = card_invoke::payload(action, &inputs) else {
            return;
        };
        if key == FORM_KEY {
            let form = self.composer_apps.lock().unwrap().form.take();
            if let Some(f) = form {
                let o = f.origin;
                self.composer_task_submitted(&o.app, &o.ext, &o.cmd, &o.conv, payload.value)
                    .await;
            }
            return;
        }
        self.card_invoke_message(key, payload).await;
    }

    /// A line for the user: in the picker for the card form, else a notice.
    fn card_notice(self: &Arc<Self>, key: &str, text: String) {
        if key == FORM_KEY {
            self.composer_apps.lock().unwrap().note = text;
            self.ca_push();
        } else {
            self.ui.info(text);
        }
    }

    /// Posts a button of the card in message `id` to the bot that sent it, and shows the answer.
    async fn card_invoke_message(self: &Arc<Self>, id: &str, payload: card_invoke::Payload) {
        let Some((row, stored, attachments)) = self.stored_card(id) else {
            return;
        };
        if !row.sender_mri.starts_with("28:") {
            self.ui.info("This card was not sent by an app.".into());
            return;
        }
        let app_id = attachments
            .as_array()
            .into_iter()
            .flatten()
            .find_map(|a| a["appId"].as_str())
            .unwrap_or_default()
            .to_owned();
        tracing::info!(app = short(&app_id), invoke = %payload.name, "card action sent");
        let answer = if self.offline.load(Ordering::Relaxed) {
            Ok(Some(fixtures::card_answer(&app_id, &payload)))
        } else {
            bots::card_invoke(
                &self.client,
                &CardInvoke {
                    app_id: &app_id,
                    bot_id: &row.sender_mri,
                    name: &payload.name,
                    value: &payload.value,
                    conversation_id: notes_free(&row.conversation_id),
                    server_message_id: &row.id,
                    display_name: &self.my_name,
                },
            )
            .await
        };
        let answer = match answer {
            Ok(body) => body.map_or(Answer::Empty, |b| card_invoke::parse_answer(&b)),
            Err(err) => {
                tracing::warn!(app = short(&app_id), %err, "card action failed");
                self.ui.banner(format!("The app did not take that: {err}"));
                return;
            }
        };
        let outcome = match &answer {
            Answer::Empty => "empty",
            Answer::Card(_) => "card",
            Answer::Message(_) => "message",
            Answer::Task(_) => "task",
            Answer::Failed { .. } => "refused",
        };
        tracing::info!(app = short(&app_id), outcome, "card action answered");
        match answer {
            Answer::Card(card) => {
                if let Some(list) = card_invoke::with_card(&attachments, &card) {
                    let mut s = self.composer_apps.lock().unwrap();
                    if s.answered.len() >= KEEP && !s.answered.contains_key(id) {
                        s.answered.clear();
                    }
                    s.answered.insert(id.to_owned(), (stored, list));
                    drop(s);
                    self.mark(|d| d.messages = true);
                }
            }
            Answer::Message(text) if !text.is_empty() => self.ui.info(text),
            Answer::Failed { status, message } => {
                self.ui.banner(if message.is_empty() {
                    format!("The app answered {status}.")
                } else {
                    format!("The app answered {status}: {message}")
                });
            }
            Answer::Task(task) => match bots::parse_task_response(&json!({"task": task})) {
                TaskOutcome::Message(text) if !text.is_empty() => self.ui.info(text),
                _ => self
                    .ui
                    .banner("This button opens a form, which cards cannot open here yet.".into()),
            },
            Answer::Message(_) | Answer::Empty => self.ui.info("Sent to the app.".into()),
        }
        // A bot that answers nothing edits the message on its own: read it again.
        if !self.offline.load(Ordering::Relaxed) {
            let (e, conv) = (self.clone(), row.conversation_id);
            tokio::spawn(async move {
                for wait in REFRESH_AFTER {
                    tokio::time::sleep(wait).await;
                    e.fetch_latest(&conv).await;
                }
            });
        }
    }

    /// Sends or edits the previewed message (`botMessagePreview`) through its bot.
    pub(super) async fn ca_preview_action(self: &Arc<Self>, action: &'static str) {
        let Some(Preview {
            origin: o,
            title,
            activity,
        }) = self.composer_apps.lock().unwrap().preview.take()
        else {
            return;
        };
        tracing::info!(app = short(&o.app.id), command = %o.cmd.id, action, "message preview action");
        let answer = if self.offline.load(Ordering::Relaxed) {
            Ok(fixtures::preview_action(&o.app.id, action, &activity))
        } else {
            bots::submit_preview_action(
                &self.client,
                &o.app,
                &o.ext,
                &o.cmd,
                CONTEXT,
                action,
                &activity,
                notes_free(&o.conv),
                &self.my_name,
            )
            .await
        };
        let note = match answer {
            Err(err) => {
                tracing::warn!(app = short(&o.app.id), %err, "message preview action failed");
                // The preview stays, so the user can try again.
                self.composer_apps.lock().unwrap().preview = Some(Preview {
                    origin: o.clone(),
                    title,
                    activity,
                });
                format!("{} failed: {err}", o.cmd.title)
            }
            Ok(body) if action == "edit" => {
                match bots::parse_task_response(body.as_ref().unwrap_or(&Value::Null)) {
                    TaskOutcome::Card { title, card } => {
                        let name = o.cmd.title.clone();
                        self.ca_open_form(o.clone(), title, card);
                        format!("Edit {name}, then preview it again.")
                    }
                    TaskOutcome::Message(text) if !text.is_empty() => text,
                    _ => format!("{} gave no form to edit.", o.cmd.title),
                }
            }
            Ok(_) => format!("Sent through {}. It appears in the chat.", o.app.name),
        };
        tracing::info!(
            app = short(&o.app.id),
            action,
            "message preview action answered"
        );
        self.composer_apps.lock().unwrap().note = note;
        self.ca_push();
        if action == "send" && !self.offline.load(Ordering::Relaxed) {
            let (e, conv) = (self.clone(), o.conv);
            tokio::spawn(async move {
                for wait in REFRESH_AFTER {
                    tokio::time::sleep(wait).await;
                    e.fetch_latest(&conv).await;
                }
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rows() -> Vec<Row> {
        let card = json!([{"contentType": "application/vnd.microsoft.card.adaptive", "content": {
            "type": "AdaptiveCard",
            "body": [
                {"type": "Input.Text", "id": "q", "label": "Question", "isRequired": true},
                {"type": "Input.ChoiceSet", "id": "c", "value": "a", "choices": [
                    {"title": "A", "value": "a"}, {"title": "B", "value": "b"}]},
            ],
            "actions": [
                {"type": "Action.Submit", "title": "Go", "data": {"k": 1}},
                {"type": "Action.Submit", "title": "Skip", "associatedInputs": "none"},
            ],
        }}]);
        rows_for_attachments(&card, "")
    }

    #[test]
    fn inputs_hold_their_starting_value_until_the_user_changes_it() {
        let rows = rows();
        let mut held = HashMap::new();
        assert_eq!(
            Value::Object(input_values(&rows, &held)),
            json!({"q": "", "c": "a"})
        );
        held.insert("c".into(), "b".into());
        held.insert("q".into(), "Lunch?".into());
        assert_eq!(
            Value::Object(input_values(&rows, &held)),
            json!({"q": "Lunch?", "c": "b"})
        );
    }

    #[test]
    fn a_required_input_that_is_empty_blocks_the_button_by_its_label() {
        let rows = rows();
        let mut held = HashMap::new();
        assert_eq!(missing(&rows, &held).as_deref(), Some("Question"));
        held.insert("q".into(), "  ".into());
        assert_eq!(missing(&rows, &held).as_deref(), Some("Question"));
        held.insert("q".into(), "Lunch?".into());
        assert_eq!(missing(&rows, &held), None);
    }

    #[test]
    fn a_button_is_found_by_its_row_and_position_and_none_skips_the_check() {
        let rows = rows();
        let actions = rows.iter().position(|r| r.kind == Kind::Actions).unwrap();
        let go = button_action(&rows, actions, 0).unwrap();
        assert_eq!(go["title"], "Go");
        assert!(checks_inputs(go));
        assert!(!checks_inputs(button_action(&rows, actions, 1).unwrap()));
        assert!(button_action(&rows, actions, 2).is_none());
        assert!(button_action(&rows, 99, 0).is_none());
    }
}
