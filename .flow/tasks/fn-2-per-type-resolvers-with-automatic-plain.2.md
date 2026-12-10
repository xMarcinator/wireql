---
satisfies: [R2]
---
# fn-2-per-type-resolvers-with-automatic-plain.2 derive(Object): resolve plain fields from the backing struct

## Description
The derive that implements a field trait for each struct field matching a schema field.

**Size:** M
**Files:** `crates/wireql-macros/src/object.rs`, `crates/wireql-macros/src/lib.rs`, `crates/wireql/src/lib.rs`, `example/tests/ui/*`
**Touches:** [crates/wireql-macros/src/**, crates/wireql/src/lib.rs, example/tests/**]

### Approach
- Mirror `select.rs`: parse `#[wireql(on = ..)]`, per-field `field = ..` and `skip`.
- Type checking is done by the generated trait's signature, not by the macro: the impl returns `self.field.clone()`.
- Struct fields that match no schema field are an error unless `skip`; this catches typos.

### Investigation targets
**Required** (read before coding):
- `crates/wireql-macros/src/select.rs:20` — attribute parsing to reuse
- hooks emitted by the previous task

## Acceptance
- [ ] Round-trip test with a derived `UserRow`/`PostRow` and hand-written impls only for `posts` and `author`
- [ ] trybuild cases for each compile error in R2
- [ ] `cargo test -p wireql-example` passes

## Done summary
derive(Object) implemented: members resolve same-named schema fields; field=/skip attributes; name and leaf-type mismatches are compile errors at the member. Trait shape changed to ResolveField<S, C, const NAME> after the marker-projection form failed coherence across crates.

stage: plan-sync - skipped(config: planSync.enabled != true)
## Evidence
- Commits:
- Tests: cargo test -p wireql-example
- PRs: