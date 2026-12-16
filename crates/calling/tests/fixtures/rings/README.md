# Ring and end-callback fixtures (regression)

For `tests/call_fixtures_rings.rs`. Each kind of caller has `<kind>.ring.json` (the decoded
`callNotification` push, shape of the live 2026-11-19 and later rings) and `<kind>.end.json` (the
body of a `call/end` callback). Every id, name, tenant, link and the phone number are invented
(ids `00000000-...`, names `... Example`, number in the fictional 555-01xx range).

| File | Caller | Notes |
|---|---|---|
| `one_to_one_orgid` | work colleague, same tenant | no `callModalities` (audio assumed) |
| `other_tenant` | another company | different `tenantId`, `Audio` and `Video` |
| `guest` | `8:teamsvisitor` | |
| `teams_free_8live` | Teams free (`8:live`) | empty `displayName`, no `tenantId` |
| `pstn_4` | phone number (`4:`) | no `displayName`, no `tenantId` |
| `bot_28` | bot (`28:`) | no `tenantId` |
| `group_thread` | group chat call | `groupChat` and `groupContext` thread, `isMultiParty`, `meetingProperties` |
| `multi_party_on_direct_thread` | flagged multi-party, but its chat is a 1:1 chat's | a third person added to a 1:1 call |

The end codes are ones seen in live logs (`0/0`, `0/5003 Removing`, `410/3808 MediaError`,
`410/301028 OfferContentTypeNotConsistent`, `603/10003 Declined`, ...). They are not tied to the
caller kind: they only give each end test a different reason to parse.
