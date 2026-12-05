# Audit: channel Workflows (webhook to channel), Teams web vs IronTeams

Date: 2026-12-05. Source: the live Teams web client (`https://teams.cloud.microsoft/`, work
account), **read only**, plus the IronTeams code on `dev` (297612b3) and the local IronTeams cache
(read-only SQLite query, structure counts only). Nothing was created, saved, edited, turned off or
deleted. No tokens, cookies, tenant/user/team ids, colleague names, message text or webhook URLs
are recorded. Channel names are written as "a private channel".

Evidence tags: **SEEN** = observed in the live UI. **CODE** = read from the Workflows app's JS
bundles (`res.public.onecdn.static.microsoft/s01-teamsworkflows/automationsapp/assets/*.js`).
**CACHE** = counted from IronTeams' own message cache. **UNVERIFIED** = inferred, not observed.

## 1. What the Workflows app is

- A first-party Teams app, id `c3a1996d-db0f-4857-a6ea-7aabf0266b00` (CODE: `workflowsAppId`),
  rendered in a cross-origin iframe `https://automations.teams.cloud.microsoft/home`
  (`name=embedded-page-container`, title "Workflows") (SEEN).
- The channel dialog is the same app in a modal iframe with query keys `subContext=channelworkflows`,
  `renderMode=modal`, `channelId`, `channelName`, `teamId`, `teamName`, `groupId`, `tenantId`,
  `userId`, `theme`, `locale`, `ringId` (SEEN, values not recorded).
- It talks to the host through a private messenger (`sendCommand({command: "getAuthToken",
  resources: [<resource>]})`), not plain teams-js; standalone (outside Teams) it falls back to MSAL
  (CODE). It loaded standalone in a browser tab and listed nothing without the host token (SEEN).
- Under the hood everything is Power Automate (Microsoft.ProcessSimple). A client-side GraphQL
  schema (local resolvers) sits on top: `Workflow { webhookUrl: SManualTriggerCallbackUrl,
  runHistories, flowOwners, powerPlatformConnections, recurrenceInfo, … }` (CODE).

## 2. Entry points

| Entry point | Teams web | IronTeams |
|---|---|---|
| App bar "Workflows" (Home / Templates / Chat tabs) | Yes (SEEN) | Yes: native "workflows" screen (`apps_flows.slint`), Workflows is kept native, never web-hosted (`webhost_open.rs` test) |
| Channel header "…" → Workflows | Yes: menu order … Get email address, **Workflows**, Leave/Archive/Delete channel (SEEN) | Item exists (`web_parity.slint` `ChannelHeaderItems`), but it only runs `flows-enter`: opens the generic screen with **all** flows, no channel context, no templates |
| Channel dialog content | Modal: template search, "Build from scratch", "Create a workflow" carousel (6 cards incl. "Send webhook alerts to a channel"), "Your workflows" with filters **Available in this channel** / Workflows / AI Workflows, Refresh, See all, "Workflows Home" button (SEEN) | None |
| Message "…" → More actions → Workflows | Not offered on a Workflows bot card: the More actions submenu rendered empty there (SEEN). On user messages not checked | More actions has "Create a task" only |
| Chat header "…" → Workflows | Not present in a self chat or a group chat menu (SEEN). Chat webhooks come from the template "Send webhook alerts to a chat" | None (not needed for parity) |
| Workflow card footer "Get template" link | In every card the template posts (SEEN, CACHE) | Rendered as a link (markdown via `StyledText`); opens in the browser |

## 3. The webhook-to-channel flow, step by step (Teams web)

From the channel page (the user's normal path):

1. Channel header **…** → **Workflows** → modal "Workflows" opens (loading spinner, then content).
2. Card **Send webhook alerts to a channel** ("Get updates in Teams from tools like GitHub,
   Zapier, or any apps compatible with webhook").
3. Form "Untitled workflow" with one Microsoft Teams step titled
   **"Send webhook alerts to <channel name>"**, description "Generate a webhook URL that lets
   anyone send external systems updates into a channel using rich adaptive cards or message
   cards.", and two required pickers **Team the channel is in** and **Channel**, both
   **pre-filled** from the channel context. Buttons **Save** (enabled) and **Back** (SEEN).
   Small Teams bug: the team picker shows the channel's name as its value.
4. **Save** creates the flow (not pressed). Then the UI shows the webhook link with a copy button
   (UNVERIFIED in this audit; the details page later offers "Copy webhook link", SEEN).

From the Workflows app (Templates tab), the same template asks for the team first (list of the
user's teams), then the channel (that team's channels); Save stays disabled until both are set
(SEEN). Searching "webhook" lists four templates (SEEN):
- Send webhook alerts from anyone to Teams
- Send webhook alerts from people in your org to Teams
- Send webhook alerts to a chat
- Send webhook alerts to a channel

### What the flow is (CODE)

- Trigger `manual`: `{"type": "Request", "kind": "TeamsWebhookV2", "inputs":
  {"triggerAuthenticationType": "Tenant" | "All", "triggerAllowedUsers": …, "schema": …}}`.
  "Anyone" = `All` (signature-only URL), "people in your org" = `Tenant` (caller needs an Entra
  token). The accepted body schema is
  `{"type": "message", "attachments": [{"contentType": "application/vnd.microsoft.card.adaptive",
  "content": {"$schema", "type": "AdaptiveCard", "version", "body": [...]}}]}`.
- Action: `OpenApiConnection` on `shared_teams`, `operationId: "PostCardToConversation"`,
  `parameters: {poster: "Flow bot", location: "Channel", "body/recipient/groupId",
  "body/recipient/channelId", "body/messageBody": <the attachment's content>}` (one post per
  attachment). `connectionReferences: {shared_teams: {api: {id: …/apis/shared_teams},
  connectionName: <the user's Teams connection>}}`.
- Details page text (SEEN): "This automated workflow starts when a card is sent to the webhook
  link … must include either an adaptive card or message card formatted payload … Only POST
  requests are accepted. The max payload is 256 KB."

## 4. Endpoints, auth and shapes (CODE unless noted)

Base (the "original" route): `https://api.flow.microsoft.com/providers/Microsoft.ProcessSimple/environments/{env}`
with `api-version=2016-11-01`; `{env}` may be `~default`. Token resource
`https://service.flow.microsoft.com` (IronTeams `Audience::Flow`; reads verified live earlier).
Inside the Teams host the app instead goes through Power Platform API (`ppapi`, `api-version=1`,
path prefix `/powerautomate`, host from environment discovery); the original route is the
documented fallback and is what IronTeams already uses.

| Operation (`_operationName`) | Method + path (under the base) | Body / answer |
|---|---|---|
| listFlows | `GET /flows` + filter | `value[]` of flows (`name`, `properties.displayName/state/definitionSummary/…`) |
| channel filter ("Available in this channel") | `GET /flows?$filter=operations/any(operation: operation/teams.groupId eq '{groupId}' and operation/teams.channelId eq '{channelId}')&$expand=definition` | same; UNVERIFIED that the 2016-11-01 route honours it |
| chat filter | `$filter=operations/any(operation: operation/teams.chatId eq '{chatId}')&$expand=definition` | |
| message actions | `$filter=properties/definitionSummary/triggers/any(t: t/api/name eq 'teams' and t/operationId eq 'ForASelectedMessageV2')` | |
| getFlow | `GET /flows/{flow}` (`$expand=definition` for the detail) | flow with `properties.definition` |
| getTriggers | `GET /flows/{flow}/triggers` | `value[]` |
| getManualTriggerCallbackUrl (the webhook URL) | `POST /flows/{flow}/triggers/manual/listCallbackUrl` | answer `.response` = `{value: <url>, method, basePath, queries: {…, sig}}`. **The URL is a secret** |
| createFlow | `POST /flows` | `{"properties": {"definition": {...}, "connectionReferences": {...}, "displayName": "...", "templateName": "<template id>"}}` |
| updateFlow | `PATCH /flows/{flow}` | `{"properties": {...}}` (rename = `displayName`) |
| toggleFlow | `POST /flows/{flow}/start` or `/stop` | empty; matches IronTeams' `start_request`/`stop_request` |
| deleteFlow | `DELETE /flows/{flow}` | status |
| runFlow / triggerFlow | `POST /flows/{flow}/triggers/{trigger}/run` | matches IronTeams' `run_request` for `manual` |
| getFlowRunHistories | `GET /flows/{flow}/runs` | `value[]` (`properties.status/startTime/endTime/trigger`) |
| run detail | `GET /flows/{flow}/runs/{run}` | |
| getFlowOwners / addFlowOwner / removeFlowOwner | `GET /flows/{flow}/owners`, `POST /flows/{flow}/modifyowners?cascadeoperation=true` | |
| getFlowConnections | `GET /flows/{flow}/connections` | |
| listTemplates / getTemplate | `GET /galleries/public/templates?api-version=…&$filter=properties/categoryNames/any(x:x eq 'neptune_teams_pa_home')`, `GET /galleries/public/templates/{id}?$expand=definition,connectionReferences.api.properties` | |
| connections | `https://api.powerapps.com/providers/Microsoft.PowerApps/apis/shared_teams/connections?$filter=environment eq '{env}'` | resource `https://service.powerapps.com/` (**no IronTeams audience yet**) |
| connector dynamic values | `/apis/{api}/connections/{conn}/listEnum`, `listDynamicProperties` (resource `https://apihub.azure.com`) | not needed: IronTeams has the teams/channels |

## 5. Existing workflows (read only)

- Workflows app → Home → "Your workflows" → See all: filters Workflows / AI Workflows, All /
  Active / Inactive, search, Refresh. **5 workflows, all named "Send webhook alerts to <private
  channel>", all Active**, each posting to a different private channel of one team (SEEN).
- Row "…" menu: **Edit, Turn off, Details, Delete** (SEEN).
- Details page: name + **Rename**, the template description, status, **Turn off**, **Edit**,
  "…" (only **Delete**), **Copy webhook link**; "How to run this workflow after setup"; **Run
  history** table (Start time, Status, Refresh; each start time is a link to the run); **Owners**
  (add/remove) (SEEN). The checked one showed 4 visible runs, weekly, all Succeeded.
- The webhook URL is never displayed as text, only copied (SEEN).

## 6. Card rendering

- In the channel the post is from **"Workflows"** (bot avatar), an Adaptive Card with a colored
  header container (title, subtitle, right-aligned status word), a FactSet, a bullet line, a
  separator, the footer "<user> used a Workflow template to send this card. [Get template](…)"
  and an `Action.OpenUrl` button (SEEN). Message menu: Follow thread, Copy link, Save, Remind me,
  Pin, Mark as unread, Share to Outlook, Immersive Reader, Report, More actions (SEEN).
- IronTeams cache (CACHE): **730** posts from sender name "Workflows" (MRI `28:358f0194-…`) in 6
  conversations, all `RichText/Media_Card`, all `application/vnd.microsoft.card.adaptive`
  version 1.2, the footer is **inside the card JSON** in all 730. Element counts: TextBlock 3470,
  Column 822, Container 801, Action.OpenUrl 719, ActionSet 585, ColumnSet 418, FactSet 83,
  Action.ToggleVisibility 5. Properties: `wrap` 3058, `spacing` 1281, `separator` 1109,
  `isSubtle` 468, `bleed` 61, container styles good 28 / attention 22 / warning 11 /
  emphasis 5 / **positive** 5, `horizontalAlignment: right` 5, TextBlock `style: heading` 2.
- IronTeams renderer (`teams-proto/src/chat_card.rs` + `ui/molecules/card_view.slint`) handles
  TextBlock (size, weight, color, isSubtle, markdown links), RichTextBlock, FactSet, Image,
  ColumnSet/Column (auto/stretch/weighted), Container bands (emphasis/good/attention/warning/
  accent), ActionSet + card `actions` with `Action.OpenUrl` (browser) and Submit/Execute. A UI
  test already draws a Workflows-style card (`ui_tests/channels.rs`
  `a_workflows_card_is_drawn_with_a_colored_band_facts_columns_and_buttons`).
  Missing: `separator` lines (1109 uses), `spacing`, `horizontalAlignment` (the right-aligned
  status word), style `positive` (unmapped, falls back to the parent band) and TextBlock
  `style: heading`, `Action.ToggleVisibility` (button shown disabled), `bleed`. None of these
  lose text; they lose layout.

## 7. Gap table

| Feature | Teams web | IronTeams | Effort |
|---|---|---|---|
| Channel "…" → Workflows opens a channel-scoped view | Modal with templates + "Available in this channel" | Opens the global list, no channel context | S |
| Templates list (Workflows home/templates, search) | Yes | No | M |
| Create "Send webhook alerts to a channel" (team/channel pre-filled) | Yes | No (no `POST /flows`) | M |
| Pick the Teams connection (`shared_teams`) for the flow | Automatic | No `service.powerapps.com` audience | S (list) / L (create a new connection with consent) |
| Show / copy the webhook URL (`listCallbackUrl`) | "Copy webhook link" | No | S |
| "Anyone" vs "people in my org" (`triggerAuthenticationType`) | Two templates | No | S (once create exists) |
| List workflows of this channel | Filter on `teams.groupId/channelId` | No filter | S (+ client-side fallback) |
| List all workflows, Active/Inactive filter, search | Yes | List only, no filter/search | S |
| Trigger label for webhook flows | "Webhook" | Maps only `TeamsWebhook`; `TeamsWebhookV2` shows raw | S |
| Run history | Table, click-through to a run | Table (time, duration, trigger, status), no detail | S (list done) / M (run detail) |
| Turn on / off | Yes | Yes, request **unverified live** | S (verify) |
| Run now | n/a for webhooks | Button flows only, **unverified live** | S (verify) |
| Delete | Yes | No | S |
| Rename | Yes | No | S |
| Owners (view/add/remove) | Yes | No | M |
| Edit / Build from scratch (designer) | Yes | No ("Building flows is done in Power Automate") | L (or open the web app) |
| Workflows bot cards in channels | Full | Text, facts, columns, bands, links, buttons OK | done |
| Card layout details (separator, alignment, `positive`, heading, ToggleVisibility) | Yes | Missing | S-M |

## 8. Recommended implementation plan (ordered slices)

1. **Verify what exists (S).** One live, owner-approved check of `start`/`stop` on a throwaway
   flow; read `GET /flows/{id}?$expand=definition` for one webhook flow to confirm the trigger
   `kind` (`TeamsWebhookV2` vs `TeamsWebhook`) and the `PostCardToConversation` parameters.
   Fix `trigger_text` to label both kinds "Webhook".
2. **Channel-scoped Workflows view (S).** Channel menu → Workflows passes `teamId/groupId +
   channelId`; the screen shows "Available in this channel" first: try the server `$filter`,
   fall back to `$expand=definition` and match `body/recipient/groupId`/`channelId`
   client-side. Add Active/Inactive filter and search to the list.
3. **Webhook URL (S).** `teams_proto::workflows::callback_url(env, flow)` =
   `POST …/triggers/manual/listCallbackUrl`; a "Copy webhook link" button on webhook flows.
   Copy to clipboard only, never log it (`logsafe` must redact `sig`), never show it in full.
4. **Delete + Rename (S).** `DELETE /flows/{id}`, `PATCH /flows/{id}` `{properties:
   {displayName}}` behind the existing confirm form.
5. **Create "Send webhook alerts to this channel" (M).** New `Audience::PowerApps`
   (`https://service.powerapps.com/`) to find the user's `shared_teams` connection; build the
   definition in code (trigger `Request`/`TeamsWebhookV2` + `PostCardToConversation`, see §3) or
   fetch the gallery template; `POST /flows`; then call slice 3 and show the link with Copy.
   Dialog: name (pre-filled "Send webhook alerts to <channel>"), who can post (anyone / my org),
   team and channel pre-filled from the channel (pickers from local data, no free text). Same
   dialog from the Workflows screen with team/channel pickers. If no Teams connection exists,
   say so and offer "Open in Power Automate" for now (creating a connection needs consent: L).
6. **Run detail (M).** `GET /flows/{id}/runs/{run}` (status, error, trigger time); a failed run
   shows why.
7. **Card layout polish (S-M).** `separator`, `spacing`, `horizontalAlignment`, style
   `positive` = good, TextBlock `style: heading`, `Action.ToggleVisibility` (toggle row
   visibility by id).
8. **Later.** Owners, templates gallery beyond webhooks, chat webhooks ("Send webhook alerts to a
   chat"), and the designer (open `make.powerautomate.com` or the web app for Edit).

Risks: the write requests have never been sent from IronTeams' client id; Microsoft may
require the ppapi route for writes from Teams-like clients (fallback: same calls under
`/powerautomate` with `api-version=1`). The webhook URL is a bearer secret: treat it like a token.
