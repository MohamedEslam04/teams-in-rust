#!/usr/bin/env bash
# Opens a PR that refreshes the API baselines (api/baselines/) and the OpenAPI reference
# (api/openapi.json) from what the app observed on this machine.
# Design: docs/designs/api-drift-phases-2-4.md, section 5. Usage: scripts/drift-pr.sh
#
# Needs git, gh (logged in) and ironteams-cli (the IRONTEAMS_CLI variable, or on PATH). It runs in
# a temporary worktree of origin/dev, so your own checkout is not touched.
set -euo pipefail

cli="${IRONTEAMS_CLI:-ironteams-cli}"
# Source files that decide what `drift export` writes. A CLI built before a change in them can
# write a stale api/openapi.json.
guarded=(crates/teams-proto/src/endpoints.rs crates/teams-proto/src/drift crates/teams-proto/src/openapi.rs)

for tool in git gh "$cli"; do
    if ! command -v "$tool" >/dev/null 2>&1; then
        echo "drift-pr: $tool is needed but was not found (set IRONTEAMS_CLI for ironteams-cli)" >&2
        exit 1
    fi
done

cd "$(git rev-parse --show-toplevel)"
git fetch --quiet origin dev

# 1. Is the CLI as new as origin/dev?
version_line="$("$cli" --version)"
sha="$(printf '%s\n' "$version_line" | sed -n 's/^.*(\([0-9a-zA-Z]*\))$/\1/p')"
warning=""
if [[ -z "$sha" || "$sha" == "unknown" ]] || ! git cat-file -e "${sha}^{commit}" 2>/dev/null; then
    warning="cannot tell whether the CLI is current (it says: $version_line)"
elif ! git merge-base --is-ancestor "$sha" origin/dev ||
    ! git diff --quiet "$sha" origin/dev -- "${guarded[@]}"; then
    warning="CLI is older than origin/dev: openapi.json may be stale (it says: $version_line)"
fi
if [[ -n "$warning" ]]; then
    echo "warning: $warning" >&2
    answer="n"
    read -r -p "Continue anyway? [y/N] " answer || answer="n"
    case "$answer" in
        y | Y | yes | YES) ;;
        *)
            echo "stopped"
            exit 1
            ;;
    esac
fi

# 2. A worktree of origin/dev in a temporary folder, on a branch of its own.
branch="feat/baselines-$(date +%Y%m%d-%H%M)"
tmp="$(mktemp -d)"
wt="$tmp/worktree"
committed="no"
pushed="no"
cleanup() {
    git worktree remove --force "$wt" >/dev/null 2>&1 || true
    rm -rf "$tmp"
    git worktree prune
    # Keep the branch only when it holds a commit that was not pushed.
    if [[ "$committed" == "no" || "$pushed" == "yes" ]]; then
        git branch -D "$branch" >/dev/null 2>&1 || true
    fi
}
trap cleanup EXIT
git worktree add --quiet -b "$branch" "$wt" origin/dev

# 3. Export the baselines and the reference.
"$cli" drift export --to "$wt/api/baselines"

# 4. Nothing changed: stop.
if [[ -z "$(git -C "$wt" status --porcelain -- api)" ]]; then
    echo "nothing changed: no PR"
    exit 0
fi

# 5. Commit, push and open the PR.
git -C "$wt" add -- api/baselines api/openapi.json
git -C "$wt" commit --quiet -m "feat(api): refresh the API baselines" \
    -m "Exported with ironteams-cli drift export. $version_line"
committed="yes"
git -C "$wt" push --quiet -u origin "$branch"
pushed="yes"

files="$(git -C "$wt" diff --name-status HEAD~1 HEAD |
    awk '{ kind = ($1 == "A") ? "added" : "changed"; printf "- %s `%s`\n", kind, $2 }')"
body="$(printf 'Baselines and the OpenAPI reference exported from the shapes the app observed.\n\n%s\n\nReview the diff: no key may look like an id or a name. CLI: %s.\n' "$files" "$version_line")"
(cd "$wt" && gh pr create --base dev --head "$branch" \
    --title "feat(api): refresh the API baselines" --body "$body")
