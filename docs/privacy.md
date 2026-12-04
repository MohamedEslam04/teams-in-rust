# Privacy: what IronTeams sends

IronTeams sends nothing about you or your use of it unless you turn on **Send problem reports**
in Settings > Privacy. It is off by default and off in demo mode.

When it is on, IronTeams sends a short report in one case only: Microsoft changed something
IronTeams reads (a field that is gone, a field of another type, or a value IronTeams does not
know), and the change was confirmed by three answers in a row. Each report goes to the IronTeams
issue tracker through a small service, and opens or updates one issue for that change.

Settings > Privacy > **Reports sent** lists every report this computer sent, newest first, exactly
as it was sent, with the time and what the service answered. A report that could not be delivered
is listed as "Not sent". The list is the file `reports/<account>/sent.jsonl` in the IronTeams data
folder; delete it and the list is empty.

## Every field of a report

A report has exactly these fields. Each comes from a fixed set, so there is no field that could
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
- Your IP address is seen by the service like any web request, but it is not stored.
- Anything about what you do in the app.

The service checks every report again and refuses one that has anything outside the table above.
Examples of accepted and refused reports are in [`api/reports/fixtures/`](../api/reports/fixtures/);
the app's tests build them from the same type that is sent.

## Turning it off

Turn the switch off in Settings > Privacy. IronTeams stops sending at the next attempt, in every
window. The service can also tell the app to stop (for an old version, for example); the app then
sends nothing for the rest of that run.

`IRONTEAMS_REPORTS_URL` replaces the address reports are sent to (for testing); it is listed in
the diagnostics bundle.
