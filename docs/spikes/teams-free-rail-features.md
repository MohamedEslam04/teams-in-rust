# Spike: Teams free rail features (Activity, Calendar, Calls, OneDrive)

Date: 2026-12-05. Source: the live Teams free web client (`https://teams.live.com/v2/`), signed in
with the user's personal test account, read only. No tokens, cookies, names, emails or message
bodies are recorded here: only hosts, paths, header names and JSON key names with value types.

## How this was gathered (and its limits)

- The Teams v2 web client makes **all** API calls from a web worker
  (`/v2/worker/precompiled-web-worker-*.js`, behind the `/v2/serviceworker.js` service worker).
  Neither a page-level fetch/XHR hook nor the extension's network log saw a single API request,
  only CDN chunk loads. So the endpoints below come from two sources:
  1. **Live calls made from the page** with the web client's own tokens (from its MSAL
     localStorage cache, used in memory only): read-only `GET`s, plus one skypetoken exchange
     (`POST authz/consumer`, the same call the client makes on every refresh). Marked **LIVE**.
  2. **The client's JS bundles** (`config-life-*.js` = the consumer build config,
     `r_data-resolvers-*`, `services-io-*` chunks). Marked **CODE**.
- The test account has an **empty** Activity feed, **no** calendar events in a ±200-day window and
  has **never** made a call. So item shapes for Activity and call logs could not be seen live; the
  calendar item shape comes from the client's field list (CODE).
- Rail of this account, read from the DOM (`[data-tid=app-bar-wrapper]`), in order:
  **Chat, Meet, People, Copilot, Communities, Calendar, Activity**. No Calls, no OneDrive/Files,
  and no "more apps" button. (`config-life` has a *fallback* default entitlement list
  `Activity, Communities, Chat, Calls, Calendar`, but the account's real rail has no Calls.)

## Shared plumbing (all features)

Hosts, from the authz answer's `regionGtms` (LIVE; also cached by the client in localStorage
`tmp.auth.v1.<id>.Discover.DISCOVER-REGION-GTM`):

| key | host |
|---|---|
| `chatService` | `https://msgapi.teams.live.com` |
| `chatServiceAfd` | `https://teams.live.com/api/chatsvc/consumer` |
| `middleTier`, `teamsAndChannelsService`, `mtImageService`, `consumerLicenses`, `groupsService` | `https://teams.live.com/api/mt` |
| `middleTierSvcEndpointMetadata.tokenScopes[0]` | `https://mtsvc.fl.teams.microsoft.com/teams.mt.readwrite` |
| `groupsServiceV2` / `communitiesServiceV2` | `https://teams.live.com/api/groups` (scope `groupssvc.fl.teams.microsoft.com/teams.readwrite`) |
| `searchService` | `https://teams.live.com/api/search` (scope `searchsvc.fl.teams.microsoft.com/teams.search.readwrite`) |
| `eventService` | `https://teams.live.com/api/events` (Teams free "events") |
| `userIntelligenceService` | `https://teams.live.com/api/nss` |
| `unifiedPresence` | `https://presence.teams.live.com` |
| `ams` | `https://us-api.asm.skype.com` |
| `calling_callControllerServiceUrl` | `https://api.cc.skype.com` |

Skypetoken exchange (LIVE):

- `POST https://teams.live.com/api/auth/v2.0/authz/consumer`
- `Authorization: Bearer <MSA token for https://auth.fl.teams.microsoft.com/teams.auth.readwrite>`
- **From a browser origin it needs `x-ms-client-type`**: without it, or with `web`, the answer is
  `400 "Client-Type header missing or invalid."`. `x-ms-client-type: cdlworker` plus
  `x-ms-client-version: 1415/<ver>` (and `ms-teams-authz-type: TokenRefresh`) gave `200`.
  IronTeams' `personal::skypetoken` (`crates/teams-proto/src/personal.rs:327`) sends neither
  header; it works today without an `Origin`, but add `x-ms-client-type: cdlworker` if it ever
  starts to fail with that 400.
- Answer keys: `skypeToken{skypetoken:string, expiresIn:number, skypeid:string,
  signinname:string, isBusinessTenant:boolean}`, `regionGtms{...}`, `regionSettings{
  isUnifiedPresenceEnabled, isOutOfOfficeIntegrationEnabled, isContactMigrationEnabled,
  isAppsDiscoveryEnabled, isFederationEnabled: boolean}`, `consumerLicenseDetails{teamsFree{
  maxMeetingDurationMinutes, maxMeetingParticipants: number, copilotEnabled,
  callRecordingEnabled, premiumMeetingOptionsEnabled, ...: boolean}}`. (The client's parser also
  reads `region, licenseDetails, tokens, userRegion, partition, mri, skypeId` when present.)
- Note: the skypetoken the client caches in localStorage (`Discover.SKYPE-TOKEN.item.skypeToken`)
  is stored **empty**; it lives only in the worker's memory.

Access tokens present in the client's MSAL cache (target only): `mtsvc.fl.../teams.mt.readwrite`,
`auth.fl.../teams.auth.readwrite`, `groupssvc.fl.../teams.readwrite (+teams.communities.export)`,
`graph.microsoft.com/Files.ReadWrite openid profile` (minted on demand; used for the storage
quota and file sharing), plus Copilot/augloop/consent/profile-card ones. All are opaque MSA
tokens (not JWTs), so audience/scope cannot be decoded from them. **No Graph Calendars scope**:
Teams free calendar does not go through Graph.

Chat service request headers that worked (LIVE): `Authentication: skypetoken=<t>`,
`X-Skypetoken: <t>`, `Accept: application/json; ver=1.0;`, `BehaviorOverride: redirectAs404`.
This is what `headers_for_personal` already sends for `Backend::ChatService`
(`crates/teams-proto/src/http.rs:174`).

Middle tier request headers that worked (LIVE): `Authorization: Bearer <mtsvc token>` only;
`x-ms-client-type` was not required (same 200 with and without). This matches
`headers_for_personal` for `Backend::TeamsApi` (bearer from `Tokens::spaces`, minted with
`personal::MT_SCOPE`).

---

## Activity

**Exists in Teams free: YES.** It is on the account's rail (app id
`14d6962d-6eeb-4f48-8890-de55454bb136`, `data-tid="activity-list-container"`, header
"Filter" button). This account's feed is empty (`data-tid="empty-feed-list-text"`).

Endpoint (CODE: the client's constant `eJ="48:notifications"`, same as work; LIVE: host answers):

- `GET https://msgapi.teams.live.com/v1/users/ME/conversations/48%3Anotifications/messages?view=msnp24Equivalent|supportsMessageProperties&pageSize={n}&startTime=1`
- Auth: chat-service skypetoken headers above.
- LIVE answer for this account: **`404`**, body `{errorCode:number, message:string(JSON:
  {subCode:"LocationLookupFailed", details:"Location lookup failed for thread
  19:stream01_<id>@thread.v2", ...}), standardizedError{errorCode, errorSubCode,
  errorDescription}}`. So on Teams free `48:notifications` is an alias for a per-user
  `19:stream01_…@thread.v2` stream thread that the service creates lazily on the first
  activity. **A 404 with subCode `LocationLookupFailed` must be read as an empty feed**, not an
  error.
- `48:mentions` (IronTeams' Mentions filter source) answers **`501` "feature not flighted"** on
  Teams free: derive the Mentions filter from the main feed for personal accounts instead.
- The conversation list (`GET /v1/users/ME/conversations?view=msnp24Equivalent&pageSize=200&startTime=1`)
  answered `200` with only `48:notes` among system threads for this account (the stream threads
  are not listed).
- Item shape: not observable (empty feed). The client models items as the same `FeedActivity`
  GraphQL type as work (`r_data-resolvers-activity`), so the row format is expected to be the
  work one (`properties.activity` with `activityType`/`activitySubtype`, …), plus Teams free
  specific kinds such as communities (`CommunitiesFeedTitleLocaleParams`,
  `CommunitiesFeedLocationLocaleParams` in the schema).

Reuse in IronTeams:

- `crates/teams-proto/src/activity.rs` (`Client::activity`, `activity_read_horizon`,
  `mark_activity_read`, `mark_all_activity_read`) builds URLs from `self.chat_service()`, which is
  already the Teams free chat service for a personal client. Reusable as is, plus: map
  `404 LocationLookupFailed` to an empty list / horizon 0, and skip `48:mentions` for personal.
- Gate: `crates/ironteams/src/backend/activity.rs:468` (`if self.client.is_personal()`) and
  `crates/ironteams/src/backend/account_gate.rs` `starts()` (add `Activity` for personal).
- UI: drop `"activity"` from `coming-soon()` in `crates/ironteams/ui/stores/account_store.slint:13`
  and update `crates/ironteams/src/ui_tests/app_bar.rs:95-126`.

**Recommendation: BUILD.** Low cost (existing code + empty-feed mapping). Live-verify the item
shape once the personal account has some activity (e.g. a reaction or reply from the user's
own second account, which the live-test scope allows).

## Calendar

**Exists in Teams free: YES.** On the rail (app id `ef56c0de-36fc-4ef8-b417-3d82ba9d073c`), with
a work-week grid, "Today", "Join with an ID", "Meet now" and "New meeting". The consumer config
also ships Google Calendar sync (`services-google-calendar-sync-*`,
`r_data-resolvers-browser-google-calendar-sync`, scope `www.googleapis.com/auth/calendar`) and
"virtual consumer events" (`eventService`).

Endpoint (LIVE + CODE):

- `GET https://teams.live.com/api/mt/beta/me/calendarEvents?StartDate={ISO8601}&EndDate={ISO8601}`
  (CODE: `MiddleTier.V1.Private.GET_CALENDAR_EVENTS = "beta/me/calendarEvents?StartDate={startDate}&EndDate={endDate}"`
  in `r_data-resolvers-browser-calendar`; the consumer build uses the MT V1 handler and the
  `mtResourceV2` audience, with `x-ms-client-type`/`x-ms-client-version` headers.)
- Auth: `Authorization: Bearer <mtsvc.fl.teams.microsoft.com/teams.mt.readwrite token>`.
- LIVE answer: `200 application/json`
  `{"type":"Microsoft.Teams.MiddleTier.Calendar.Contracts.Models.CalendarEvent","value":[]}`
  for ±30 and ±200 days (the account has no events).
- Item fields (CODE, the client's `CalendarEventSelectFields`, same MT contract as work):
  `attendees, bodyContent, bodyContentType, bodyPreview, categories, cleanGlobalObjectId,
  clientOptimisticEventId, contextId, doNotForward, endTime, eventTimeZone, eventType,
  hasAttachments, iCalUid, isAppointment, isAllDayEvent, isCancelled, isOnlineMeeting,
  isOrganizer, isPrivate, isReminderSet, isResponseRequested, joinOnlineMeetingUrl,
  lastModifiedTime, location, mailboxAddress, meetingAgenda, myResponseType, objectId,
  onlineMeetingConfLink, onlineMeetingConferenceId, onlineMeetingTollFreeNumbers,
  onlineMeetingTollNumber, organizerAddress, organizerName, reminderMinutesBeforeStart,
  schedulingServiceUpdateUrl, seriesMasterId, showAs, skypeTeamsData, skypeTeamsMeetingUrl,
  shortOnlineMeetingJoinUrl, startTime, subject, teamsVtcTenantId, meetingTemplateId`.
  Types not observed live (empty); expect strings for ids/times/urls and booleans for `is*`.
- Other MT calendar paths in the same table (CODE, all relative to `.../api/mt/`):
  `beta/me/calendarEvents/{eventId}?useICalUId={b}&eventType={t}&eventStartDateTime={dt}` (one
  event), `beta/me/calendarEvents/{eventId}/respond?useICalUId={b}&...` (RSVP),
  `beta/me/calendarEvents/{eventId}?useICalUId={b}` (DELETE),
  `beta/me/calendarEvents/privateMeeting/{eventId}?useSchedulingService=true&useGraphApi=false`
  (update), `beta/me/calendarEvents/privateMeeting/exchangeandlink?useGraphApi=false`,
  `beta/me/calendarEvents/schedulingService/delete`. Graph-style
  `/v2.0/me/events/{eventId}/{responseAction}` also appears in `services-io-new-calendar`
  (work path).

Reuse in IronTeams:

- MT plumbing is already there for personal: `backend_of_personal` routes
  `teams.live.com/api/mt/*` to `Backend::TeamsApi`, `headers_for_personal` adds the MT bearer
  (`Tokens::spaces`, `personal::MT_SCOPE`, `personal::MIDDLE_TIER`), and
  `Client::no_middle_tier_token` skips the call if the MT token was refused
  (`crates/teams-proto/src/client.rs:391`). **This spike verifies the MT host + scope work.**
- New code: the work calendar reads Graph `calendarView` (`crates/calendar/src/api.rs:18`,
  `crates/calendar/src/event.rs` parser, `crates/ironteams/src/backend/cal.rs` delta loop). Teams
  free needs an MT reader: `GET {mt}/beta/me/calendarEvents?StartDate&EndDate` and a parser from
  the MT `CalendarEvent` fields above into the existing event model (no delta: poll the visible
  range). Creating a Teams meeting already uses MT
  (`crates/calendar/src/teams_meet.rs:116`, `beta/me/calendarEvents/privateMeeting/schedulingService/create`)
  and should work against the consumer MT base.
- Gate/UI: `account_gate.rs` `starts()` (add `Calendar` for personal), `account_store.slint:13`,
  `app_bar.rs` test.

**Recommendation: BUILD** (read view via MT first; RSVP/new meeting via the same MT table next).
Live-verify item value types after the user adds an event to the personal account's calendar.

## Calls (call history, voicemail)

**Exists in Teams free web: NO Calls app.** The account's rail has no Calls entry (app id
`20c3440d-c67e-4420-9f80-0e50c39693df` is absent from the DOM), there is no "more apps" flyout,
and Teams free has no phone numbers, so no voicemail or dial pad. Calls themselves exist (1:1 and
group VoIP from a chat, Meet now; `calling_callControllerServiceUrl=api.cc.skype.com`,
`calling.web.skype.com` in the consumer config).

Evidence about call history on the service side (LIVE):

- `GET https://msgapi.teams.live.com/v1/users/ME/conversations/48%3Acalllogs/messages?view=msnp24Equivalent|supportsMessageProperties&pageSize=5&startTime=1`
  → **`404 LocationLookupFailed`**, the same lazy-stream answer as `48:notifications` (not the
  `501 not flighted` that `48:mentions` gives). So the consumer chat service knows `48:calllogs`;
  it is likely created on the first call. Not verified (the account has never called).
- No voicemail endpoint applies to Teams free.

Reuse in IronTeams: `crates/calling/src/history.rs` already parses `48:calllogs` pages via the
chat service; it would work unchanged on a personal client if the thread fills. Note also that
personal accounts currently have call buttons disabled (`crates/ironteams/src/ui.rs:749`,
`DirectCallStore.available = false`), which is a separate gap (Teams free can call).

**Recommendation: REMOVE "Calls" from the rail for Teams free** (Teams free has no Calls app and
no voicemail). Optional follow-up: after one 1:1 call between the personal account and the
user's other account, re-run the `48:calllogs` GET; if it then returns call-log messages, a call
history list could live inside Chat/People later, but it is not a rail page in Teams free.

## OneDrive / Files

**Exists in Teams free web: NO.** No OneDrive or Files rail app for this account (app id
`5af6a76b-40fc-4ba1-af29-8f49b08e44fd` absent; `config-life` even lists it under
`appsDisallowedForActivities`). Files exist only **inside chats** (attachments and the chat
"Files" tab), stored in the user's personal OneDrive.

What the consumer client uses for files (CODE, `config-life` + `async-entry`):

- `ODCConvergedEndpoint = https://my.microsoftpersonalcontent.com` (scope
  `https://my.microsoftpersonalcontent.com/v2/.default`), `vroomEndpointBaseUrl =
  https://api.onedrive.com` (consumer OneDrive "Vroom" API), share links on `https://1drv.ms`,
  `pushchannel.1drv.ms`, `https://onedrive.live.com/?gologin=true` for "open in OneDrive".
- `https://graph.microsoft.com/Files.ReadWrite` (MSA Graph token in the cache) is used as the
  unified storage quota scope.
- Not exercised live (the cached Graph token was expired and minting a new one would need an
  MSAL call; no files were opened).

Reuse in IronTeams: `crates/onedrive` speaks Graph `/me/drive` for work. Graph `/me/drive` also
serves personal OneDrive with an MSA Graph token, so a OneDrive page *could* be built, but it
would be an IronTeams-only feature, not a Teams free one. Chat file sending for Teams free is a
separate (chat) concern and would use the endpoints above.

**Recommendation: REMOVE "OneDrive" from the rail for Teams free** (Teams free has no OneDrive
app). Revisit only as a deliberate IronTeams extra.

---

## Summary of rail changes

| Rail item | Teams free has it? | Action | Main work |
|---|---|---|---|
| Activity | Yes | Build | Reuse `activity.rs`; treat `404 LocationLookupFailed` as empty; no `48:mentions` (501) |
| Calendar | Yes | Build | New MT reader `GET {mt}/beta/me/calendarEvents?StartDate&EndDate` + MT `CalendarEvent` parser |
| Calls | No (no app, no voicemail) | Remove from rail | Optional: `48:calllogs` re-check after a call |
| OneDrive | No (files live in chats) | Remove from rail | None for the rail |

UI touch points: `crates/ironteams/ui/stores/account_store.slint` (`coming-soon()` and the
hidden-entry function), `crates/ironteams/ui/organisms/app_rail.slint`,
`crates/ironteams/ui/pages/coming_soon.slint` (may become unused), `crates/ironteams/src/ui.rs`
(~749), test `crates/ironteams/src/ui_tests/app_bar.rs:95-126`. Engine gate:
`crates/ironteams/src/backend/account_gate.rs` `starts()`.
