# lock-order

`locks.py <crate src dir>` is a read-only scan of the app engine (`crates/ironteams/src`) for the deadlock class that shipped twice: a `std::sync::Mutex` locked again while its guard is alive (0.2.9: `store` -> `members_known` -> `store`), and two locks taken in opposite orders in different places. It reads `.rs` files only, runs nothing and writes nothing. Exit status 1 when it finds a re-entry or an inversion, so CI fails.

It finds the `Mutex`/`RwLock` fields of `struct Engine` (plus `cal` and the guard methods `direct()`, `calls_state()`), works out per function which locks it takes (directly and through the `Engine` methods it calls), and for every guard checks what is locked while it is alive (`let g = ..lock()` until `drop(g)` or the block's end; a temporary until the end of its statement, match arm or `if let` block).

Limits: text matching, not a parser. Methods are matched by name only (two `Engine` methods with one name are merged), calls through closures, traits, other types or `tokio::sync::Mutex` fields are not followed, test files and `#[cfg(test)] mod` blocks are skipped, and a guard moved out of its function is not tracked. A finding can be a false positive (read the lines it prints); silence is not proof.

`run-fixtures.sh` is the self-test: every `fixtures/bad_*` directory must be flagged and every `fixtures/ok_*` directory must come out clean. CI runs both (`lock-order` job in `.github/workflows/ci.yml`).
