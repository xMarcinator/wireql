---
satisfies: [R1, R3]
---
# fn-4-loader-caching-and-a-time-based-idle.1 Opt-in caching with prime and clear

## Description
Result cache checked before a key joins a batch and filled when a batch succeeds.

**Size:** M
**Files:** `crates/wireql-loader/src/lib.rs`
**Touches:** [crates/wireql-loader/src/lib.rs]

### Approach
- Cache `Option<V>` so a missing key is remembered too.
- Write the tests first; each fails by assertion on the current code through the existing `Loader::new` entry point where possible.
- Cover the stop case: all waiters dropped before the batch runs (R3).

### Investigation targets
**Required** (read before coding):
- `crates/wireql-loader/src/lib.rs` — whole file, 305 lines, including the seven existing tests

## Acceptance
- [ ] Tests for every clause of R1 and for R3
- [ ] The seven existing tests pass unchanged

## Done summary
Loader::cached() with done + in-flight maps, prime/clear/clear_all; stale batches cannot write after clear. Tests: once per key across batches and while a batch runs, missing keys remembered, failed batch not cached, waiters dropped before send and while running.

stage: plan-sync - skipped(config: planSync.enabled != true)
## Evidence
- Commits:
- Tests: cargo test -p wireql-loader
- PRs: