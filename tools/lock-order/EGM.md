# lock-order

## Overview
A read-only Python scan of the app engine for deadlocks of one class: a `std::sync::Mutex` locked again while its guard is alive (0.2.9: `store` -> `members_known` -> `store`), and two engine locks taken in opposite orders. Not part of the Cargo workspace; CI runs it in the `lock-order` job of `.github/workflows/ci.yml` (no build). Files: `locks.py` (the scanner), `run-fixtures.sh` (its self-test), `fixtures/` (Rust snippets that are never compiled), `README.md` (what it checks and its limits).

## Interface
- `python3 -I locks.py <crate src dir> [--edges]`: prints each finding (file, line of the first lock, line of the second, function, how the first guard is held, how the second lock is reached), or one summary line; `--edges` also lists every held -> taken lock pair. Exit 0 nothing found, 1 a finding, 2 bad usage [locks.py:main].
- `bash run-fixtures.sh`: runs the scanner on each `fixtures/*/` directory; `bad_*` must exit 1, `ok_*` must exit 0; exit 1 when any does not.

## Invariants
- It reads files only: no writes, no subprocess, no network [locks.py].
- The locks are the `Mutex<..>`/`RwLock<..>` fields of `struct Engine` found in the scanned tree, plus `cal` and the guard methods `direct()` and `calls_state()` (`EXTRA_FIELDS`, `ACCESSORS`). `tokio::sync::Mutex` fields are not locks here.
- A guard is alive from its `let` until `drop(var)` or the block's end; a temporary until the end of its statement, match arm, or `if let`/`match`/`for` block; a plain `if`/`while` condition's temporary ends before the block [locks.py:scan].
- Methods are followed by name only, through `self`/`e`/`engine`/`eng`/`this`/`en` receivers; test files and `#[cfg(test)] mod` blocks are skipped. Silence is not proof; a finding can be a false positive.
- A fixture directory needs a `struct Engine { .. }` with its lock fields and an `impl Engine`; file names must not contain `test`.

## Verification
- `bash tools/lock-order/run-fixtures.sh && python3 -I tools/lock-order/locks.py crates/ironteams/src`
