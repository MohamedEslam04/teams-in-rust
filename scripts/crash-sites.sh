#!/usr/bin/env bash
# Writes worker/src/generated/sites.json: every crates/<crate>/src/**/*.rs path that has ever
# existed in git history (docs/designs/crash-reports.md, "Site list"). The crash route accepts a
# panic `site` only from this list (or `<dependency>`). The list only grows: a deleted or renamed
# file keeps its entry, so installs on older versions are not refused, and a PR that adds a .rs
# file needs no extra commit. Needs the full history (checkout with fetch-depth: 0).
set -euo pipefail

root=$(git rev-parse --show-toplevel)
out="$root/worker/src/generated/sites.json"
mkdir -p "$(dirname "$out")"

# Plain characters only, so a path can be written into JSON as it is.
keep='^crates/[A-Za-z0-9_.-]+/src/[A-Za-z0-9_./-]+\.rs$'

{
  # --no-renames: a rename shows as a delete and an add, so the new path is listed too.
  git -c core.quotepath=false -C "$root" log --all --no-renames --name-only --diff-filter=A \
    --format= -- 'crates/*/src/*.rs'
  # Also what is checked out now, in case the history is shallow.
  git -c core.quotepath=false -C "$root" ls-files -- 'crates/*/src/*.rs'
} | grep -E "$keep" | LC_ALL=C sort -u | awk '
  BEGIN { printf "[" }
  { printf "%s\n  \"%s\"", (NR > 1 ? "," : ""), $0 }
  END { printf "\n]\n" }
' >"$out"

echo "wrote $(grep -c '"' "$out") sites to $out"
