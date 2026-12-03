# backend/composer_apps

## Overview
Composer "+" picker for the open chat's installed apps: debounced composeExtension queries, result rows and card previews, with demo fixtures. Also the inputs and bot buttons of app cards (a poll's choices and Vote, an approval's Approve and Reject) and the card form and message preview of an action command.

Files:
- `cards.rs`: Inputs and buttons of cards. A message card's input values (`State.typed`, by message id) are kept here and the card is drawn again from them (`Engine::card_changes`, read by `card_rows`); typing is kept without a redraw, a choice or toggle click redraws. A button with `Action.Submit`/`Action.Execute` goes to the bot that sent the message (`teams_proto::card_invoke::payload`, `apps::bots::card_invoke`); a card the bot answers with replaces the stored one while the stored message is unchanged (`State.answered`), a line becomes a notice, and the newest page is read again after 1.5 s and 5 s so a bot that edits the message shows it. The card form of an adaptive-card task module (`TaskOutcome::Card`) is drawn in the picker (`State.form`, key "task"); its submit button sends the values as the task result (`composer_task_submitted`). A `botMessagePreview` answer is kept as `State.preview`; Send and Edit post `botMessagePreviewAction` with the previewed activity.
- `card_preview.rs`: Derives a result-list row (title, subtitle, thumbnail) from a messaging-extension ResultItem, falling back to an Adaptive Card's first two TextBlocks and first Image.
- `fixtures.rs`: Synthetic demo/test data for the composer apps picker: fake chatentitlements, search results, task/submit answers and an app manifest, parsed by the real app_store::bots parsers.

## Interface
- `[card_preview.rs:Preview]` pub struct {title: String, subtitle: String, image: Option<String>}; derives Debug, Clone, PartialEq, Eq
- `[card_preview.rs:preview_of]` pub fn preview_of(item: &app_store::bots::ResultItem) -> Preview; explicit title/subtitle/image win, else Adaptive Card texts/image; empty title becomes "Card"
- `[cards.rs:FORM_KEY]` pub(super) const &str "task": the key `CardStore` callbacks carry for the picker's card form instead of a message id
- `[cards.rs:Engine::card_changes]` pub(in crate::backend) fn(&self, id, stored: &str) -> Changes {attachments: Option<Value>, values}; the answered card list applies only while `stored` equals the list it replaced
- `[cards.rs:Engine::card_typed/card_pick/card_act]` handlers of `ComposerAppsCmd::CardTyped/CardPick/CardAct`; `card_act` refuses a button while a required input is empty (unless `associatedInputs` is "none")
- `[cards.rs:Engine::ca_preview_action]` pub(super) async fn(&'static str "send"|"edit"): `apps::bots::submit_preview_action`; a failure keeps the preview
- `[fixtures.rs:GIF_APP]` pub const &str "demo-gifs"
- `[fixtures.rs:TICKET_APP]` pub const &str "demo-tickets"
- `[fixtures.rs:TASK_URL]` pub const &str "https://tickets.example.invalid/ironteams-demo-task"
- `[fixtures.rs:place_apps]` pub fn place_apps() -> serde_json::Value; chatentitlements-shaped JSON (6 entitlements, 6 definitions; one of them Featured/not installed; the demo Polls app has one action command, createPoll, fetchTask)
- `[fixtures.rs:query]` pub fn query(app_id: &str, command_id: &str, text: &str) -> QueryOutcome; case-insensitive substring match on canned gifs (GIF_APP/searchGifs) or tickets (TICKET_APP/findTicket); other pairs give an empty result list
- `[fixtures.rs:definition]` pub fn definition(app_id: &str) -> Option<AppDefinition>; manifest only for TICKET_APP (validDomains, webApplicationInfo), None otherwise
- `[fixtures.rs:task]` pub fn task(app_id: &str, command_id: &str) -> TaskOutcome; (TICKET_APP, reportProblem) gives a continue task with a URL, (POLL_APP, createPoll) a continue task with an adaptive-card form, else TaskOutcome::Empty
- `[fixtures.rs:submit]` pub fn submit(app_id: &str, command_id: &str, data: &Value) -> QueryOutcome; TICKET_APP with createTicket/reportProblem returns an adaptive card "TCK-200 <data.title|Untitled>"; (POLL_APP, createPoll) returns a botMessagePreview of a poll card (question, options option1..3, multi); else QueryOutcome::Empty
- `[fixtures.rs:preview_action]` pub fn(app_id, action, &Value) -> Option<Value>; "send" answers nothing (the bot posts), "edit" on POLL_APP the poll form again
- `[fixtures.rs:card_answer]` pub fn(app_id, &card_invoke::Payload) -> Value; a POLL_APP `vote` Action.Execute answers an adaptive card ("Thanks for voting", "Your vote: ...")

## Invariants
- `[card_preview.rs:MAX_CHARS]` titles/subtitles are at most 120 chars; longer text is cut to 119 chars plus an ellipsis
- `[card_preview.rs:tidy]` whitespace is collapsed to single spaces so every shown line is one line
- `[card_preview.rs:walk]` only TextBlock texts that are non-blank and the first Image with a non-empty url are collected, in document order, recursing through body/items/columns
- `[card_preview.rs:preview_of]` when the item's title is blank the subtitle takes texts[1] (the title consumed texts[0]), otherwise texts[0]
- `[card_preview.rs:preview_of]` item.image takes precedence over the card's image; empty image addresses become None; empty title becomes "Card"
- `[fixtures.rs:module doc]` all data is synthetic (example.invalid hosts) and goes through the real parse_query_response/parse_task_response/AppDefinition::parse
- `[fixtures.rs:query]` an empty or whitespace-only query matches every canned item

## Side Effects
- None

## Verification
- Run: `cargo test -p ironteams`
