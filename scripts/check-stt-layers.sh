#!/usr/bin/env bash
# Keeps the speech-to-text crate at the bottom of the layers (docs/designs/speech-to-text.md,
# slice 3): `stt` never knows about Teams, the store, the session, the voice crate, the desktop
# app or the UI, and the MCP server (crates/mcp) never depends on `store`, so it reads and writes
# transcripts through `stt` only. `architecture_tests.rs` scans source text inside `ironteams`
# and cannot see manifests, so this reads the dependency tables of the Cargo.toml files.
#
# The MCP server may run a speech-to-text engine (`transcribe_voice`), so it depends on
# `transcribe`, which takes `stt` with its `engine` feature (the helper runner, the resampler).
# That is allowed on purpose: the engines are what the user chose in Settings, and the rule that
# matters stays true one level down: `transcribe` itself never depends on `store`, the desktop app
# or the UI, so the server still never reaches the store.
#
# Run from anywhere: bash scripts/check-stt-layers.sh. Exits 1 and names each offence.
set -euo pipefail

repo="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
fail=0

# Prints the names of the dependencies of one manifest, one per line: the keys of every
# [dependencies], [dev-dependencies], [build-dependencies] and [target.*.dependencies] table, and
# the name of a [dependencies.<name>] table. A `package = "..."` rename is not followed.
dependency_names() {
    awk '
        /^[[:space:]]*\[/ {
            header = $0
            gsub(/^[[:space:]]*\[+|\][[:space:]]*\]*[[:space:]]*(#.*)?$/, "", header)
            in_deps = 0
            if (header ~ /(^|\.)(dev-|build-)?dependencies$/) {
                in_deps = 1
            } else if (match(header, /(^|\.)(dev-|build-)?dependencies\./)) {
                name = substr(header, RSTART + RLENGTH)
                gsub(/"/, "", name)
                print name
            }
            next
        }
        in_deps && /^[[:space:]]*[A-Za-z0-9_"-]+[[:space:]]*(\.|=)/ {
            key = $0
            sub(/^[[:space:]]*/, "", key)
            sub(/[[:space:]]*(\.|=).*$/, "", key)
            gsub(/"/, "", key)
            print key
        }
    ' "$1"
}

# check <manifest relative to the repo> <crate name> <banned dependency>...
check() {
    local rel="$1" crate="$2" manifest="$repo/$1"
    shift 2
    if [ ! -f "$manifest" ]; then
        echo "stt-layers: $rel does not exist"
        fail=1
        return
    fi
    local names banned
    names="$(dependency_names "$manifest")"
    for banned in "$@"; do
        if grep -qxF "$banned" <<<"$names"; then
            echo "stt-layers: $rel depends on \`$banned\`; $crate may not"
            fail=1
        fi
    done
}

check crates/stt/Cargo.toml stt teams-proto store session voice ironteams slint
check crates/mcp/Cargo.toml mcp store
check crates/transcribe/Cargo.toml transcribe store ironteams slint

if [ "$fail" -ne 0 ]; then
    echo "check-stt-layers: FAILED"
    exit 1
fi
echo "check-stt-layers: OK"
