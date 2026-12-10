---
satisfies: [R1, R2, R3]
---
# fn-1-compile-fail-tests-for-the-macros.1 Add trybuild compile-fail suites for derive(Select) and the schema macro

## Description
Automate the hand-verified compile errors with `trybuild`, with committed `.stderr` files.

**Size:** M
**Files:** `example/tests/compile_fail.rs`, `example/tests/ui/*.rs`, `example-code-first/api/tests/compile_fail.rs`, `example-code-first/api/tests/ui/*.rs`, `Cargo.toml`
**Touches:** [example/tests/**, example-code-first/api/tests/**, Cargo.toml, example/Cargo.toml, example-code-first/api/Cargo.toml]

### Approach
- Add `trybuild` as a workspace dev-dependency.
- Derive cases live in the schema-first example (it has the generated `User`/`Post`); schema-macro cases live in `blog-api`.
- Generate `.stderr` with `TRYBUILD=overwrite`, then read each one: it must show the wireql message, not an unrelated error.

### Investigation targets
**Required** (read before coding):
- `crates/wireql-macros/src/select.rs:20` — derive expansion and its errors
- `crates/wireql-macros/src/schema.rs:19` — schema macro and its errors
- `example/src/main.rs` — a valid derive to copy for the passing case

## Acceptance
- [ ] Every case in R1 and R2 exists as a `tests/ui/*.rs` file with a committed `.stderr`
- [ ] One passing case per suite
- [ ] `cargo test --workspace` passes

## Done summary
trybuild suites added: 4 derive(Select) failures + pass case in example/tests/ui, 4 schema-macro failures + pass case in example-code-first/api/tests/ui. Each .stderr read and shows the intended error.

stage: plan-sync - skipped(config: planSync.enabled != true)
## Evidence
- Commits:
- Tests: cargo test -p wireql-example -p blog-api
- PRs: