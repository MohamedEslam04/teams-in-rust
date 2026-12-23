# Privacy: what IronTeams sends

IronTeams sends crash reports unless you turn them off in Settings > Privacy. They hold no message
text, no names and no account identifiers. Nothing is sent before IronTeams has shown its notice
about crash reports once. Nothing else about you or your use of the app is sent unless you turn on
**Send problem reports** in Settings > Privacy, which is off by default. Demo mode sends nothing.

There are two kinds of reports, each with its own switch:

- **Crash reports** (on by default): IronTeams crashed, or stopped responding for 20 seconds or
  more. See [Crash reports](#crash-reports).
- **Problem reports** (off by default): Microsoft changed something IronTeams reads. See
  [Problem reports](#problem-reports).

Settings > Privacy > **Reports sent** lists every report this computer sent, of both kinds, newest
first, exactly as it was sent, with the time and what the service answered. A report that could not
be delivered is listed as "Not sent". The list is the files `reports/<account>/sent.jsonl` (problem
reports) and `reports/<account>/crash.jsonl` (crash reports) in the IronTeams data folder; delete
them and the list is empty.

## Crash reports

IronTeams sends a crash report when it panics (a bug made it stop), or when its window or its
background work did not run for 20 seconds or more. A crash that closes the app is sent at the next
start; a freeze is sent when it ends, or at the next start if the app was closed while frozen.

The first time IronTeams runs with crash reports, it shows a notice over the conversation: "IronTeams
now sends short crash reports. They hold no message text, no names and no account identifiers, and
name only the kind of account." with **Turn off** and **Privacy settings**. Nothing is sent before
that notice has been shown; a report from before waits on this computer. **Turn off** turns the
switch off and deletes what waits.

A crash report has exactly these fields. Each is a number, a value from a fixed list, or a value in
a fixed format, so there is no field that could hold a log line, an error message, a name or
anything you wrote.

| Field | Values |
| --- | --- |
| `v` | `1` |
| `install` | 32 random lowercase hex characters, new each month (the same id as problem reports) |
| `app_version` | the IronTeams version, such as `0.3.0` |
| `os` | `linux`, `windows` or `macos` |
| `arch` | `x86_64` or `aarch64` |
| `account_kind` | `work`, `personal` (Teams free) or `guest` (an account working in another organization) |
| `kind` | `panic` (a crash) or `freeze` |
| `site` | crash only: the IronTeams source file where it happened, such as `crates/ironteams/src/backend/outbox.rs`, or `<dependency>` for a file outside IronTeams |
| `line` | crash only: the line in that file, a number |
| `fatal` | crash only: `true` when the app closed, `false` when it kept running |
| `side` | freeze only: `ui` (the window) or `runtime` (the background work) |
| `bucket` | freeze only: how long it lasted, `20-60s`, `1-5m`, `over-5m`, `killed` (the app was closed while frozen) or `unknown` |
| `trail` | the names of the last commands you gave, at most 20, such as `SelectChat` or `Send` |

Examples:

```json
{"v":1,"install":"0123456789abcdef0123456789abcdef","app_version":"0.3.0","os":"windows",
 "arch":"x86_64","account_kind":"work","kind":"panic","site":"crates/ironteams/src/backend/outbox.rs",
 "line":212,"fatal":true,"trail":["SelectChat","Send"]}
{"v":1,"install":"0123456789abcdef0123456789abcdef","app_version":"0.3.0","os":"macos",
 "arch":"aarch64","account_kind":"personal","kind":"freeze","side":"ui","bucket":"1-5m",
 "trail":["Calendar"]}
```

The `trail` holds only the names of commands from a fixed list ([`api/crash/codes.json`](../api/crash/codes.json)),
never what they were about: `Send` says a message was sent, not what it said or to whom;
`SelectChat` says a chat was opened, not which. Typing, scrolling, drafts and search boxes never
enter it.

Each computer sends the same problem at most once a day. Every report updates one public issue per
problem in the [IronTeams issue tracker](https://github.com/MohamedEslam04/teams-in-rust/issues):
crashes are grouped by source file, freezes by side. The issue shows counts (installs, versions,
systems, lines, how long freezes lasted) and the three most common trails once three installs
reported the problem; it never shows an `install` id.

The service checks every crash report again and refuses one that has anything outside the table
above. Examples of accepted and refused reports are in
[`api/crash/fixtures/`](../api/crash/fixtures/); the app's tests build them from the same type that
is sent.

## Problem reports

When **Send problem reports** is on, IronTeams sends a short report in one case only: Microsoft
changed something IronTeams reads (a field that is gone, a field of another type, or a value
IronTeams does not know), and the change was confirmed by three answers in a row. Each report goes
to the IronTeams issue tracker through a small service, and opens or updates one issue for that
change.

### Every field of a problem report

A problem report has exactly these fields. Each comes from a fixed set, so there is no field that could
hold text, a value from an answer, a host name, a log line or a name.

| Field | Values |
| --- | --- |
| `v` | `1` |
| `install` | 32 random lowercase hex characters, new each month |
| `app_version` | the IronTeams version, such as `0.2.7` |
| `os` | `linux`, `windows` or `macos` |
| `account_kind` | `work` or `personal` |
| `endpoint` | the id of a Microsoft call IronTeams knows, such as `conversation_list` |
| `path` | the name of a field of that call's answer, such as `conversations[].id` |
| `change` | `missing`, `kind_changed` or `unknown_enum_value` |
| `from`, `to` | the kinds of value before and after (`null`, `string`, ...), only for `kind_changed` |

Example:

```json
{"v":1,"install":"3f9c0a0b7d1e4c5a8b2f6d9e0a1b3c4d","app_version":"0.2.7","os":"linux",
 "account_kind":"work","endpoint":"conversation_list","path":"conversations[].id","change":"missing"}
```

The `install` id links the reports of one installation within a calendar month and nothing else.
It is made at random, it is not tied to your account, and a new month gives a new one.

## What is never sent

- Message text, names, e-mail addresses, tenant or user ids, tokens or any value from an answer.
- Log lines, error messages or the text of a crash.
- Your IP address is seen by the service like any web request, but it is not stored.
- What you do in the app, beyond the names of the last commands in a crash report's `trail`
  (above). Problem reports have no trail.

The service checks every problem report again and refuses one that has anything outside its table.
Examples of accepted and refused reports are in [`api/reports/fixtures/`](../api/reports/fixtures/);
the app's tests build them from the same type that is sent.

## Turning it off

Turn **Send crash reports** or **Send problem reports** off in Settings > Privacy. IronTeams stops
sending that kind at the next attempt, in every window; crash reports waiting on this computer are
deleted. The service can also tell the app to stop (for an old version, for example); the app then
sends nothing of that kind for the rest of that run.

`IRONTEAMS_REPORTS=off` in the environment IronTeams starts from (a session profile, a launcher, a
deployment tool) turns off both kinds on that computer or in that session: nothing is sent, no
notice appears, waiting crash reports are deleted, and Settings > Privacy shows "Reports are turned
off on this computer (IRONTEAMS_REPORTS=off)." in place of the switches.

`IRONTEAMS_REPORTS_URL` replaces the address reports are sent to (for testing); it is listed in
the diagnostics bundle. Problem reports go to that address; crash reports go to the same address
with a final `/v1/report` replaced by `/v1/crash`, or with `/v1/crash` added when it does not end
in `/v1/report`.

## AI access on this computer

IronTeams sends nothing about AI access. The access log `mcp-audit.jsonl` in the data folder stays on
this computer and holds no message text. Where you let an AI app reply by itself, its lines also hold
what the AI said its source was, or why it left a reply for you; those words can name a file, a ticket
or a person. The report you save with the problem report button has the last lines of that log without
them. `auto-replies.json` holds hashes and message ids (ones older than a day go at the next reply); `held-replies/` holds the
texts left for you until IronTeams, while open, shows them or drops them (one older than an hour). What an AI app reads goes to its own
provider: see [Using IronTeams from Claude](mcp.md).

## Legal basis

The controller of the reports is the IronTeams maintainer, [MohamedEslam04 on
GitHub](https://github.com/MohamedEslam04).

Crash reports are sent on the basis of legitimate interest (GDPR Art. 6(1)(f)): finding and fixing
crashes and freezes that the maintainer cannot see on his own computers. The data is kept to the
minimum that serves this: the typed fields in the table above (`v`, `install`, `app_version`, `os`,
`arch`, `account_kind`, `kind`, `site`, `line`, `fatal`, `side`, `bucket`, `trail`), none of which
holds a name, an account identifier, message text or free text. The `install` id is random, not
tied to an account and new each month.

Crash reports keep information on this computer before they are sent (the waiting reports and the
monthly `install` id). Under the ePrivacy Directive (Art. 5(3)), nothing is sent before the notice
about crash reports has been shown, and one switch in Settings > Privacy turns them off.
`IRONTEAMS_REPORTS=off` turns them off for a whole computer or session.

Problem reports are sent only after you turn them on.

Reports end up as counts in public issues of the IronTeams issue tracker on GitHub, which show only
the typed fields above (never an `install` id) and stay there as long as the issue does. The
service keeps hashed `install` ids to count installs, and no IP address. To ask for an issue or a
report to be deleted, or for anything else about this data, open an issue in the tracker below;
include the `install` id from Settings > Privacy > Reports sent so the reports can be found.

Contact: the IronTeams issue tracker, https://github.com/MohamedEslam04/teams-in-rust/issues
