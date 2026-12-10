---
satisfies: [R1, R4]
---
# fn-2-per-type-resolvers-with-automatic-plain.1 Generate per-field resolver traits and a typed adapter

## Description
Codegen for the per-field traits, umbrella traits, a `Types`-style binding from schema struct to backing type and context, and `execute_with`. Proved by a test that implements the traits by hand.

**Size:** M
**Files:** `crates/wireql-codegen/src/lib.rs`, `example/tests/per_type.rs`
**Touches:** [crates/wireql-codegen/src/lib.rs, example/tests/per_type.rs]

### Approach
- Extend `gen_server`; keep the existing `Resolvers` trait and `Adapter` untouched.
- Put `#[diagnostic::on_unimplemented]` on each field trait, like `FieldAs` in the client crate.
- Emit hidden hooks so the two macros can name a field trait from `on = User` alone, following `gen_derive_hooks`.
- Union values need an enum over backing types that does not depend on the `Resolvers` trait.

### Investigation targets
**Required** (read before coding):
- `crates/wireql-codegen/src/lib.rs:620` — `gen_server`, the adapter to mirror
- `crates/wireql-codegen/src/lib.rs:394` — `gen_derive_hooks` pattern
- `crates/wireql-client/src/lib.rs` — `FieldAs` and its `on_unimplemented` text
- `example/src/lib.rs:136` — current resolvers to port into the hand-written test

## Acceptance
- [ ] A hand-implemented backend in `example/tests/per_type.rs` returns the same bytes as `Backend` for the queries in `tests/roundtrip.rs`
- [ ] Removing one field impl gives a compile error naming struct and field (checked by a trybuild case)
- [ ] `cargo test -p wireql-codegen -p wireql-example` passes

## Done summary
Server crate gains FieldSpec/ResolveField/NamedField/PlainAs; codegen emits Types, per-field markers, *Fields umbrella traits, *Args structs, union *Of enums and execute_with. Hand-written per-type backend answers byte-identically; missing resolver is a compile error naming the field. Deviation from the plan: one generic ResolveField<F, C> trait with a marker per field instead of one trait per field (less generated code, same errors).

stage: plan-sync - skipped(config: planSync.enabled != true)
## Evidence
- Commits:
- Tests: cargo test -p wireql-example --test per_type --test compile_fail
- PRs: