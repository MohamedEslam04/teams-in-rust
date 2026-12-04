#!/usr/bin/env bash
# Creates, edits or closes the one "Teams web client is newer than CLIENT_VERSION" issue from the
# lines of web-client-version.sh. Needs gh (with GH_TOKEN), jq and an existing `web-client` label.
#
#   web-client-issue.sh results.jsonl
# Any host newer or any extraction failed: create the issue or edit the open one. Every host
# matching: close the open one with a comment. The date a host was first seen is kept in a hidden
# `<!-- first-seen HOST=YYYY-MM-DD -->` comment of the body and read back on the next run.
set -euo pipefail

results=${1:?usage: web-client-issue.sh results.jsonl}
title="Teams web client is newer than CLIENT_VERSION"
today=$(date -u +%F)
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT

open=$(gh issue list --label web-client --state open --json number,body)
number=$(jq -r '.[0].number // empty' <<<"$open")
old_body=$(jq -r '.[0].body // ""' <<<"$open")

flagged=$(jq -rs 'map(select(.newer or .status != "ok")) | length' "$results")

if [[ $flagged -eq 0 ]]; then
  if [[ -n $number ]]; then
    gh issue close "$number" --comment "Every web client host matches CLIENT_VERSION again (checked $today). Closing."
    echo "closed issue #$number"
  else
    echo "all hosts match, no open issue"
  fi
  exit 0
fi

{
  echo "The public Teams web clients report a build newer than \`CLIENT_VERSION\`, or the build could not be read. See \`docs/spikes/web-client-version.md\` for how the build is read and compared."
  echo
  echo "| Host | CLIENT_VERSION | Web build | First seen | Status |"
  echo "| --- | --- | --- | --- | --- |"
} >"$tmp/body"
: >"$tmp/markers"
while IFS= read -r line; do
  host=$(jq -r '.host' <<<"$line")
  if [[ $(jq -r '.newer or .status != "ok"' <<<"$line") == true ]]; then
    first=$(sed -n "s/.*<!-- first-seen ${host//./\\.}=\\([0-9-]*\\) -->.*/\\1/p" <<<"$old_body" | head -n1)
    first=${first:-$today}
    status=$(jq -r 'if .status != "ok" then "build not found" elif .newer then "newer" else "up to date" end' <<<"$line")
    echo "<!-- first-seen $host=$first -->" >>"$tmp/markers"
  else
    first="-"
    status="up to date"
  fi
  jq -r --arg first "$first" --arg status "$status" \
    '"| \(.host) | `\(.client_version)` | `\(if .build == "" then "?" else .build end)` | \($first) | \($status) |"' \
    <<<"$line" >>"$tmp/body"
done <"$results"
{
  echo
  echo "Last run: $today"
  cat "$tmp/markers"
} >>"$tmp/body"

if [[ -n $number ]]; then
  gh issue edit "$number" --title "$title" --body-file "$tmp/body"
  echo "edited issue #$number"
else
  gh issue create --title "$title" --label web-client --body-file "$tmp/body"
  echo "created issue"
fi
