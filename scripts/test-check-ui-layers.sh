#!/usr/bin/env bash
# Self-test of rule 5 of scripts/check-ui-layers.sh (the literal counter and the ratchet), run in
# CI next to the check. Each directory under scripts/fixtures/ui-literals/ is one case:
#   head/        the ui/ tree to check (.slint files)
#   base/        optional; the tree to compare with (the merge base), as `--base-ui`
#   clean.txt    optional; the token-clean list
#   renamed      optional; one `<new>=<old>` path pair per line
#   expect       `count <path> <radius> <text> <weight> <pad> <elev> <line> <size>` per file with
#                literals (all of them, nothing else; line and size only in the listed files),
#                `exit <0|1>` (default 0) and `out <text>` (a line of the check's output must
#                contain it), each on its own line
# Run: bash scripts/test-check-ui-layers.sh. Exits 1 and names each case that differs.
set -euo pipefail

here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
check="$here/check-ui-layers.sh"
fixtures="$here/fixtures/ui-literals"
failed=0
ran=0

for dir in "$fixtures"/*/; do
    name=$(basename "$dir")
    ran=$((ran + 1))
    args=(--literals-only --ui "$dir/head")
    [ ! -d "$dir/base" ] || args+=(--base-ui "$dir/base")
    [ ! -f "$dir/clean.txt" ] || args+=(--clean-list "$dir/clean.txt")
    if [ -f "$dir/renamed" ]; then
        while read -r pair; do
            [ -z "$pair" ] || args+=(--renamed "$pair")
        done <"$dir/renamed"
    fi
    # No base directory: nothing to compare with, and CI must not turn that into a failure.
    [ -d "$dir/base" ] || args+=(--base-ui "$dir/head")

    want_counts=$(grep '^count ' "$dir/expect" | sed 's/^count //' | LC_ALL=C sort || true)
    want_exit=$(sed -n 's/^exit //p' "$dir/expect")
    want_exit=${want_exit:-0}

    got_counts=$(bash "$check" --counts --ui "$dir/head" | LC_ALL=C sort)
    if [ "$got_counts" != "$want_counts" ]; then
        echo "FAIL $name: counts differ"
        echo "  expected: ${want_counts:-(none)}"
        echo "  got:      ${got_counts:-(none)}"
        failed=1
    fi

    set +e
    out=$(bash "$check" "${args[@]}" 2>&1)
    got_exit=$?
    set -e
    if [ "$got_exit" -ne "$want_exit" ]; then
        echo "FAIL $name: exit $got_exit, expected $want_exit"
        echo "$out" | sed 's/^/  | /'
        failed=1
    fi
    while IFS= read -r want; do
        if ! grep -qF -- "$want" <<<"$out"; then
            echo "FAIL $name: the output has no line with: $want"
            echo "$out" | sed 's/^/  | /'
            failed=1
        fi
    done < <(sed -n 's/^out //p' "$dir/expect")
done

if [ "$failed" -ne 0 ]; then
    echo "test-check-ui-layers: FAILED"
    exit 1
fi
echo "test-check-ui-layers: OK ($ran cases)"
