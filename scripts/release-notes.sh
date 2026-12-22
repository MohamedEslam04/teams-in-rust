#!/usr/bin/env bash
# Prints the notes of one release: its section of CHANGELOG.md, then the install note.
# Usage: scripts/release-notes.sh v0.4.6 [CHANGELOG.md]
# A tag without a section (a beta, say) gets the install note alone.
set -euo pipefail
tag=${1:?usage: release-notes.sh <tag> [changelog]}
file=${2:-CHANGELOG.md}
ver=${tag#v}

# The section is every line between "## <version> - <date>" and the next "## " heading.
section=$(awk -v v="$ver" '
  /^## / { if (on) exit; on = ($2 == v); next }
  on { print }
' "$file")
# Drop the blank lines at both ends.
section=$(printf '%s\n' "$section" | sed -e '/./,$!d' | sed -e ':a' -e '/^\n*$/{$d;N;ba' -e '}')

if [[ -n "$section" ]]; then
  printf '%s\n\n' "$section"
fi
echo "Builds for Linux; Windows and macOS builds may be added to this release later. Installed copies update themselves."
echo
echo "All changes by version: [CHANGELOG.md](https://github.com/${GITHUB_REPOSITORY:-MohamedEslam04/teams-in-rust}/blob/dev/CHANGELOG.md)"
