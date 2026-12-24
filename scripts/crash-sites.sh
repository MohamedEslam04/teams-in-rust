#!/usr/bin/env bash
# Writes worker/src/generated/sites.json: every crates/<crate>/src/**/*.rs path that has ever
# existed in git history (docs/designs/crash-reports.md, "Site list"). The crash route accepts a
# panic `site` only from this list (or `<dependency>`). The list only grows: a deleted or renamed
# file keeps its entry, so installs on older versions are not refused, and a PR that adds a .rs
# file needs no extra commit. Needs the full history (checkout with fetch-depth: 0).
# It also lists `dep:<name>-<version>` for every package any Cargo.lock in history named: a panic in
# a crates.io crate is accepted as `dep:<name>-<version>/<file>`.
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
} | grep -E "$keep" >"$out.tmp"

# The patched dependencies kept in the repository (their paths are relative to it too).
{
  git -c core.quotepath=false -C "$root" log --all --no-renames --name-only --diff-filter=A \
    --format= -- 'third_party/*.rs'
  git -c core.quotepath=false -C "$root" ls-files -- 'third_party/*.rs'
} | grep -E '^third_party/[A-Za-z0-9_./-]+\.rs$' >>"$out.tmp"

# `name = "x"` then `version = "y"`, as Cargo.lock writes each package.
# shellcheck disable=SC2016 # $0 is awk's, not the shell's
packages='/^name = / { split($0, q, "\""); name = q[2] }
  /^version = / && name != "" { split($0, q, "\""); print "dep:" name "-" q[2]; name = "" }'
{
  git -C "$root" log --all --format=%H -- Cargo.lock | while read -r commit; do
    git -C "$root" show "$commit:Cargo.lock" 2>/dev/null || true
  done
  cat "$root/Cargo.lock"
} | awk "$packages" >>"$out.tmp"

LC_ALL=C sort -u "$out.tmp" | awk '
  BEGIN { printf "[" }
  { printf "%s\n  \"%s\"", (NR > 1 ? "," : ""), $0 }
  END { printf "\n]\n" }
' >"$out"
rm -f "$out.tmp"

echo "wrote $(grep -c '"' "$out") sites to $out"
