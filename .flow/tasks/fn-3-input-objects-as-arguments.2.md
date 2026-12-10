---
satisfies: [R3, R4]
---
# fn-3-input-objects-as-arguments.2 Generate input structs for client and server, and accept them in the schema macro

## Description
Codegen for the shared input struct with `ToValue`/`FromValue`, its use in selectors and resolver signatures, and `#[input]` in code-first schemas.

**Size:** M
**Files:** `crates/wireql-codegen/src/lib.rs`, `crates/wireql-macros/src/schema.rs`, `example-code-first/api/src/lib.rs`, `example-code-first/api/schema.wql`
**Touches:** [crates/wireql-codegen/src/lib.rs, crates/wireql-macros/src/schema.rs, example-code-first/**]

### Approach
- Emit the struct in `gen_common` so both sides share it.
- `leaf_type` is used for argument types in client, `Resolvers` and the per-type traits: route all three through one function that knows inputs.
- Code-first: a struct marked `#[input]` inside the schema module; regenerate `schema.wql` with `UPDATE_SCHEMA=1 cargo test -p blog-api`.

### Investigation targets
**Required** (read before coding):
- `crates/wireql-codegen/src/lib.rs:206` — `gen_common`
- `crates/wireql-codegen/src/lib.rs:433` — argument setters on selectors
- `crates/wireql-macros/src/schema.rs:128` — `structure`

## Acceptance
- [ ] Code-first test sends a mutation with an input, including a nested list field, and the resolver sees defaults applied
- [ ] trybuild cases for R4's errors
- [ ] `cargo test -p blog-api -p blog-app` passes

## Done summary
Codegen emits one struct per input (new + setters, ToValue/FromValue with defaults applied on decode), used by selectors, Resolvers and per-type Args. #[input] in #[wireql::schema]. Defaults are filled in by new(), so a current client sends every field; omission still decodes (tested).

stage: plan-sync - skipped(config: planSync.enabled != true)
## Evidence
- Commits:
- Tests: cargo test -p blog-api -p blog-app
- PRs: