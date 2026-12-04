# Spike: where the Teams web client build is public

Open question Q3 of `docs/designs/api-drift.md`: which public file of the Teams web client holds
its build version, and how that build compares with `CLIENT_VERSION` in
`crates/teams-proto/src/client_info.rs` (`49/25113001312`). Answered on 2026-12-04 with plain
`curl` and no cookies, no sign-in, a generic browser User-Agent. Used by
`scripts/ci/web-client-version.sh` and `.github/workflows/web-client-watch.yml`.

## Result

The landing page of each host carries the build. There is no `config.json`, `version.json` or
version field in `manifest.json` (404 or no version), and no `x-*` response header with a build
(`x-ring-info: web: general [assigned]` names the ring, not the build).

| | |
| --- | --- |
| URL | `https://teams.live.com/v2/` and `https://teams.microsoft.com/v2/` (the bare host redirects there) |
| Needs | a browser-like `User-Agent`. With the default curl one the page is the "Unsupported Browser" page, which has no build |
| Size | 350 to 375 KB of HTML, public, no cookies |
| Field | `<meta name="containerVer" content="26110100716">` |
| Same value in | `window.loaderConfig={experienceName:"react-web-client",build:"26110100716",...}`, `__VERSION__="26110100716"`, and the `v=` of the `report-uri` in the `content-security-policy` header |

Values seen on 2026-12-04:

| Host | Build |
| --- | --- |
| `teams.live.com` | `26101516645` |
| `teams.microsoft.com` | `26110100716` |

The two hosts are on different builds (consumer lags work by about two weeks), so both are checked.

## What the numbers mean

A build is 11 digits: `YYMMDD` plus a 5-digit counter. `26110100716` is build 716 of
2026-11-01; `26101516645` is build 16645 of 2026-10-15. `CLIENT_VERSION` is `<client id>/<build>`:
`25113001312` is build 1312 of 2025-11-30. The `49` before the slash is the client id that the
desktop client puts in `x-ms-client-version` and at the end of its User-Agent
(`Teams/24165.1410.2974.6689/49`); the web page does not expose it, so only the part after the slash
is compared. This reading of the digits comes from the values themselves, not from a Microsoft
document.

Today both hosts are newer than `CLIENT_VERSION` (about a year). The watch therefore opens its issue
on the first run; that is the real state, and the issue closes once `CLIENT_VERSION` is raised to
both builds. Whether raising it is safe is a separate check against a live sign-in.

## Extraction and comparison

```text
fetch   curl -sSL --fail -A '<generic browser UA>' https://<host>/v2/
build   first match of  <meta name="containerVer" content="([0-9]{11})"
        else            build:"([0-9]{11})"            (the loaderConfig object)
client  the text after the last "/" of CLIENT_VERSION, which must be 11 digits
newer   10#<build> > 10#<client build>   (a number compare; the digits start with the date)
```

`status` is `extract_failed`, and `newer` is `false`, when any of these holds:

* the request failed (network error, non-2xx after retries, timeout);
* neither pattern matches, for example the "Unsupported Browser" page, a consent or error page, or a
  renamed meta tag;
* the match is not exactly 11 digits;
* `CLIENT_VERSION` cannot be read or its build part is not 11 digits.

The workflow treats `extract_failed` like a newer build: it opens or keeps the issue, so a silent
break of the extraction shows up.

## Limits

* The build is the version of the web client bundle, not of the server APIs IronTeams calls. A
  newer build is a prompt to look at drift, not proof of it.
* The page is served per ring and per region; a different ring could show a different build. The
  nightly job sees whatever the default ring of a GitHub runner is given.
* Microsoft can rename the meta tag at any time. The `build:"..."` fallback and the
  `extract_failed` status exist for that.
