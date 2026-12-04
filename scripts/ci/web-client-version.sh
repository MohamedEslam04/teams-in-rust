#!/usr/bin/env bash
# Prints the build of the public Teams web clients and how it compares with CLIENT_VERSION, one JSON
# line per host:
#   {"host","build","client_version","newer":bool,"status":"ok|extract_failed"}
# Source and rule: docs/spikes/web-client-version.md. Nothing is signed in to; only the public
# landing page is fetched. Always exits 0: the workflow reads the lines.
#
#   web-client-version.sh [client_info.rs]
# Needs curl and jq.
set -euo pipefail

info=${1:-crates/teams-proto/src/client_info.rs}
hosts=(teams.live.com teams.microsoft.com)
# The pages answer "Unsupported Browser" (without the build) to a client that is not a browser.
ua='Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/126.0.0.0 Safari/537.36'

# `49/25113001312` -> `25113001312` (the part after the slash); empty when absent or malformed.
client_version=$(sed -nE 's/^pub const CLIENT_VERSION: &str = "([^"]*)";.*/\1/p' "$info" 2>/dev/null | head -n1 || true)
client_build=${client_version##*/}
[[ $client_build =~ ^[0-9]{11}$ ]] || client_build=""

# Prints the 11-digit build of one page on stdout, nothing when it is not there.
extract_build() {
  local page
  page=$(curl -sSL --fail --max-time 60 --retry 2 -A "$ua" "https://$1/v2/" 2>/dev/null || true)
  local re_meta='<meta name="containerVer" content="([0-9]{11})"'
  local re_cfg='build:"([0-9]{11})"'
  if [[ $page =~ $re_meta ]]; then
    printf '%s' "${BASH_REMATCH[1]}"
  elif [[ $page =~ $re_cfg ]]; then
    printf '%s' "${BASH_REMATCH[1]}"
  fi
}

for host in "${hosts[@]}"; do
  build=$(extract_build "$host" || true)
  status=ok
  newer=false
  if [[ -z $build || -z $client_build ]]; then
    status=extract_failed
  elif ((10#$build > 10#$client_build)); then
    newer=true
  fi
  jq -cn --arg host "$host" --arg build "$build" --arg cv "$client_version" \
    --argjson newer "$newer" --arg status "$status" \
    '{host: $host, build: $build, client_version: $cv, newer: $newer, status: $status}'
done
exit 0
