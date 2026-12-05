# Personal Microsoft accounts (Teams free)

IronTeams can run a personal Microsoft account (Teams free, `teams.live.com`, MRIs `8:live:…`)
next to work accounts. This is Track B of the personal-account work
([concepts brief](../egm/concepts_brief.md) history, author decisions of 2026-11-25); Track A
(switching accounts by restarting IronTeams) already exists and needed no change.

**Status: implemented, not yet seen working live.** The sign-in, the token requests, the
skypetoken answer and the Teams free hosts follow the Gate 0 spike
([docs/spikes/personal-auth.md](../spikes/personal-auth.md)) and the endpoints read from a live
teams.live.com session on 2026-11-25. No request of this path has been sent from IronTeams with a
real account yet, so every wire format below is UNVERIFIED until the live check at the end of this
page has run.

## Adding one

Settings › Accounts › Add an account (or **Add account** in the menu under your picture): pick
**Personal account (Teams free)**. The sign-in runs right there (the browser opens, the page shows
progress and Cancel), and the account is named from who signed in; no name to type. Then
**Switch now**, or switch later from the account list or the picture menu (a "Teams free" badge marks it).
A user with no account yet can also pick it on the login screen: the code screen has a
"Use a personal account (Teams free)" link, and a personal account refused by the work sign-in
(AADSTS500200) gets a "Sign in with a Teams (free) account" button; either adds a `personal` account
next to any work one and signs in to it. The account gets the tenant segment `consumers`, its own keyring entry
(`<label>@consumers`) and its own message cache (`cache-<label>-consumers.sqlite`). It can also be
a guest in work organizations: those show as entries of their own in "Accounts and orgs"
([orgs.md](orgs.md); how they are found is UNVERIFIED). The account lists mark it with a "Teams
free" badge.

## Sign-in

The device code does not work for a personal account with the Teams audience (Microsoft refuses
first-party consent through it, spike result). So a personal account signs in with the
authorization code flow and PKCE, with the Teams free web client
`4b3e8f46-56d3-427f-b1e2-d239b2ea6bca`. That client is a single-page app: Microsoft accepts only
its own redirect, `https://teams.live.com/v2`. A loopback `http://localhost:<port>/` is refused on
the sign-in page ("The provided value for the input parameter 'redirect_uri' is not valid", seen
live 2026-12-04, which is why 0.2.5's sign-in failed); `/v2`, `/v2/` and `/v2/auth` pass that
check (an unauthenticated probe, no account involved).

1. IronTeams opens `https://login.microsoftonline.com/consumers/oauth2/v2.0/authorize` in a
   Chromium `--app` window of the web host, the same way as the work browser sign-in, with
   `response_type=code`, `response_mode=query`, `redirect_uri=https://teams.live.com/v2`, the
   scope `https://auth.fl.teams.microsoft.com/teams.auth.readwrite offline_access openid`, an S256
   challenge and a random `state`. The login screen (or Accounts in Settings) says to finish in
   that window; closing it cancels.
2. When Microsoft redirects to `https://teams.live.com/v2?code=…&state=…`, the window takes that
   request over DevTools before the Teams page loads, so the page never sees or spends the code.
   IronTeams checks the address and the state, closes the window and redeems the code at
   `…/consumers/oauth2/v2.0/token` with the verifier.
3. Every token request of a personal account carries `Origin: https://teams.live.com` from the
   start (a single-page app's code and refresh token are refused without it, AADSTS9002327). On
   that refusal alone a request is sent once more; never more than twice, because every refused
   token request counts against the account.
4. The refresh token goes to the system keyring, like a work account's. A single-page app's
   refresh token lasts a day at most, so the sign-in comes back about once a day. The window
   keeps each personal account's own browser profile (`<data>/personal-sign-in/<label>`, deleted
   with the account), so Microsoft remembers the account and that sign-in finishes by itself or
   with one click.

The sign-in waits 10 minutes for the browser. The code, the verifier and the state are never
logged.

## Session

A refresh (at start, before a token expires and after a 401 from the chat service) is:

| Step | Request | Credentials |
|---|---|---|
| 1 | `POST login.microsoftonline.com/consumers/oauth2/v2.0/token`, `grant_type=refresh_token`, scope `…/teams.auth.readwrite offline_access` | the refresh token |
| 2 | `POST https://teams.live.com/api/auth/v2.0/authz/consumer` | `Authorization: Bearer` with step 1's token |
| 3 (optional) | the token request again for `https://mtsvc.fl.teams.microsoft.com/teams.mt.readwrite offline_access` | the refresh token step 1 returned |

Step 3 is for profiles (names). When Microsoft refuses it, it is not asked again until the next
start, and the middle tier is not called.

The skypetoken answer is read where the work answer has it (`tokens.skypeToken`) or where the
Skype answer has it (`skypeToken.skypetoken`). The chat service is `regionGtms.chatService` when it
is a Teams free chat host, else `https://msgapi.teams.live.com`. A personal session never falls back
to a work host.

## Which host gets which credential

This table is the contract for credential scoping (`teams_proto::http::headers_for_personal`). Hosts
and path prefixes match exactly, over https on the default port; a host is never matched by its
suffix, so `msgapi.teams.live.com.example` and `evilteams.live.com` get nothing.

| URL | Gets |
|---|---|
| `https://msgapi.teams.live.com/…` | skypetoken (`X-Skypetoken` and `Authentication: skypetoken=…`), `Origin: https://teams.live.com` |
| `https://teams.live.com/api/chatsvc/consumer/…` | the same |
| `https://teams.live.com/api/mt/…` | the middle-tier bearer and the skypetoken |
| `https://presence.teams.live.com/…` | skypetoken |
| `https://*.asm.skype.com/…` (pictures, voice messages) | `Authorization: skype_token …` |
| any other path of `teams.live.com` (meeting and invite links) | nothing |
| every work Teams host (`*.teams.microsoft.com`, Graph, …) | not sent at all: `Error::NotForPersonal` |
| anything else (a link in a message) | nothing (user agent only) |

A work account's client gives every Teams free host nothing. One process runs one account, so one
kind; a client never takes over a sign-in of the other kind.

## What works, what is coming, what is hidden

Teams free has 1:1 and group chats, meetings and calls, a calendar, communities, files and an
Activity feed, and no channels. For a personal account IronTeams has:

| Feature | State |
|---|---|
| Sign-in, staying signed in, sign-out, removing the account | built, UNVERIFIED live |
| Chat list (1:1, group, meeting chats, self notes) | built, UNVERIFIED live |
| Open a chat, history, send, edit, delete, react, mark read | built (the work chat code on the Teams free chat service), UNVERIFIED live |
| New messages | polling every 20 s (`teams_proto::trouter::poll`): no Teams free push channel is known yet. New messages arrive up to 20 s late; typing indicators do not show |
| Chat titles | a chat's topic, else the name on its last message from someone else; the member list of a Teams free chat is not read yet |
| Names and photos | names from messages; profiles and photos through the Teams free middle tier when Microsoft grants its token (UNVERIFIED) |
| Presence of others | read from `presence.teams.live.com` (UNVERIFIED host; a refusal is only logged) |
| Own presence and status | coming soon |
| Activity | built: the `48:notifications` feed on the Teams free chat service; a feed with no activity yet (404 `LocationLookupFailed`) is empty; Mentions come from the main feed (`48:mentions` answers 501); item shape UNVERIFIED live |
| Calendar | built, read-only: the events of the shown dates from the middle tier (`GET /beta/me/calendarEvents`), with join links and the local reminders; no new event, answer, edit, Show as, categories, extra calendars, sharing or work location (Teams free has none of the Graph services behind them); item shape UNVERIFIED live (the test account has no events) |
| Calls, OneDrive | hidden (Teams free has neither app: calls start from a chat, files live in chats) |
| Call buttons in chats | off |
| Teams and channels | hidden (Teams free has none): no Channels chip, no "Teams and channels" section, no "Your teams and channels" menu entry, no "Chats and channels together" option |
| App Store | hidden (Teams free has no apps; the app service is work-only) |
| Work location | hidden (no row in the picture menu; Teams free has none) |
| Schedule a meeting | hidden (chat header, its menu and the "+" picker; the Teams free calendar is read-only here) |
| Tag mentions (Activity) | hidden (Teams free has no tags) |
| Untitled group chats | titled with the members' names, as a work chat is: their members are read once from the chat's thread (UNVERIFIED live); a name is shown only for members IronTeams knows (from their messages or a profile read), else the chat stays "Group chat" |
| Communities (Teams free) | coming soon (not in the app bar yet) |
| New chat, people search | coming soon (the work people search is work-only) |
| Desktop notifications | coming soon: they come from the push channel, which a personal account does not have yet; no calls ring |
| Command line (`ironteams-cli`), MCP server | work accounts only |

The engine starts only the parts above for a personal account
(`crates/ironteams/src/backend/account_gate.rs`); every other request would go to a work-only
service and fails at once without being sent.

## Live check

Run with your own personal Microsoft account. Sign in once; if Microsoft sends an "unusual
sign-in" email, stop and note it here. Do not script or repeat the sign-in.

1. Install the CI build of this branch. Settings › Accounts › **Personal account (Teams free)**,
   then **Switch now** once it is added.
2. The Microsoft page opens in a small IronTeams sign-in window (the Accounts page shows the
   progress). Sign in with the personal account. Expected: the window closes by itself and
   IronTeams goes on to the chat list.
   - If the window shows an error page about the redirect address, record its text: the
     registered redirect has changed.
   - The next day, the session's refresh token has run out: the sign-in window opens again and
     should finish by itself (or with one click on the account).
3. The chat list shows your Teams free chats. Open one: its messages load.
4. Send a message from IronTeams; check it arrives in the Teams free app or teams.live.com.
5. Send a message to it from the other side; it shows in IronTeams within about 20 seconds.
6. The app bar has no Teams, Calls, OneDrive or Store entry (the picture menu has no "Set work location", the chat list no Channels chip); Activity opens (empty until there is activity) and Calendar shows the events, read-only.
7. Quit and start IronTeams again: it opens without a new sign-in.
8. After more than 24 hours, start it again: it still opens without a sign-in (the refresh-token
   lifetime of this client is the open question of the spike).
9. Switch to your work account from the profile menu and back: each opens its own chats.
10. Send the log file (`logs/` in IronTeams' data folder, or the bundle `ironteams
    --report-problem` writes) with the results. It holds the hosts,
    statuses, AADSTS codes and whether the `Origin` header was needed (`personal sign-in: the token
    service wants the Teams free origin`), never a token, a name or a message.

Record the date, the result of each step and the AADSTS codes here. A step that passes turns its
row in the table above from UNVERIFIED to verified with that date.

## Follow-ups

- The Teams free push channel (trouter), for live messages, typing and incoming calls.
- Thread members for chat titles, 1:1 detection (`threadProperties.uniquerosterthread`), new chats.
- Own presence, calls and meetings, calendar, OneDrive personal, Activity, communities.
- `ironteams-cli` and the MCP server for personal accounts.

## Results

Not run yet.

Docs synced to commit 95e6783a ("fix(teams-free): hide the controls a Teams free account cannot use, name untitled group chats", 2026-12-05), for the personal-account work only.
