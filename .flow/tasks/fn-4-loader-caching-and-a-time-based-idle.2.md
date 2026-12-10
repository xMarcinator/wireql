---
satisfies: [R2]
---
# fn-4-loader-caching-and-a-time-based-idle.2 Time-based idle window

## Description
`.idle(d)`: replace the yield-once idle check with 'no key for `d`' when set.

**Size:** M
**Files:** `crates/wireql-loader/src/lib.rs`
**Touches:** [crates/wireql-loader/src/lib.rs]

### Approach
- Use the same timer mechanism `max_wait` uses today; do not add a runtime dependency.
- Test with tasks that sleep a few hundred microseconds before `load`, and assert one batch.

### Investigation targets
**Required** (read before coding):
- `crates/wireql-loader/src/lib.rs` — `YieldNow` and the `max_wait` timer

## Acceptance
- [ ] Tests for every clause of R2
- [ ] Existing tests pass unchanged

## Done summary
Loader::idle(window): batch sent when no key arrived for the window; zero keeps the poll-based check. No timer: waiters keep yielding, documented as a cost. Tests: late keys collected in one batch, limit still splits, max_wait still bounds, zero window = default.

stage: plan-sync - skipped(config: planSync.enabled != true)
## Evidence
- Commits:
- Tests: cargo test -p wireql-loader
- PRs: