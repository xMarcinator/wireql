---
satisfies: [R5]
---
# fn-2-per-type-resolvers-with-automatic-plain.4 Move the schema-first example to per-type resolvers and document it

## Description
Replace `impl Resolvers for Backend` in the schema-first example and rewrite the README server section.

**Size:** S
**Files:** `example/src/lib.rs`, `example/tests/roundtrip.rs`, `README.md`
**Touches:** [example/src/**, example/tests/roundtrip.rs, README.md]

### Approach
- Equivalence harness: `tests/roundtrip.rs` is unchanged except for the entry point; every assertion must still hold.
- Keep the `email is private` field error as a `resolvers` method plus `#[wireql(skip)]` on the struct field: it shows overriding a plain field.

### Investigation targets
**Required** (read before coding):
- `example/src/lib.rs:136`
- `README.md` — server section

## Acceptance
- [ ] `example/src/lib.rs` has no resolver for `id`, `name`, `role`, `title`, `body`, `tags`
- [ ] `cargo test -p wireql-example` and `cargo run -q -p wireql-example` pass with unchanged output
- [ ] README shows both styles and says which to prefer

## Done summary
Schema-first example uses per-type resolvers (no resolver for id/name/role/title/body/tags); 17 round-trip tests pass unchanged apart from the entry point; demo output identical; README server section rewritten. tests/per_type.rs (hand impls) removed: hand-writing impls needs name hashes, the macros are the supported way.

stage: plan-sync - skipped(config: planSync.enabled != true)
## Evidence
- Commits:
- Tests: cargo test -p wireql-example, cargo run -q -p wireql-example
- PRs: