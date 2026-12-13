#!/usr/bin/env bash
# Self-test of the lock-order scanner: it must flag every fixtures/bad_* directory (exit 1) and
# report nothing for every fixtures/ok_* directory (exit 0).
set -u
here="$(cd "$(dirname "$0")" && pwd)"
failed=0
for dir in "$here"/fixtures/*/; do
  name="$(basename "$dir")"
  case "$name" in
    bad_*) want=1 ;;
    ok_*) want=0 ;;
    *) echo "unknown fixture kind: $name"; failed=1; continue ;;
  esac
  python3 -I "$here/locks.py" "$dir" > /dev/null
  got=$?
  if [ "$got" -eq "$want" ]; then
    echo "ok   $name (exit $got)"
  else
    echo "FAIL $name: exit $got, wanted $want"
    python3 -I "$here/locks.py" "$dir"
    failed=1
  fi
done
exit "$failed"
