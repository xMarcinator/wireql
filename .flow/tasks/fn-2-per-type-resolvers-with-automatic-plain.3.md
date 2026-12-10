---
satisfies: [R3, R4]
---
# fn-2-per-type-resolvers-with-automatic-plain.3 #[wireql::resolvers] impl blocks with context and argument injection

## Description
The attribute macro that keeps the impl block as written and adds one field-trait impl per method.

**Size:** M
**Files:** `crates/wireql-macros/src/resolvers.rs`, `crates/wireql-macros/src/lib.rs`, `crates/wireql/src/lib.rs`, `example/tests/ui/*`
**Touches:** [crates/wireql-macros/src/**, crates/wireql/src/lib.rs, example/tests/**]

### Approach
- Leave the user's methods in place and have the trait impl call them, so they stay callable and rust-analyzer completes inside them.
- The context parameter is recognised by its type being `&<ctx>`; on root types `self` is the context.
- Schema arguments not named by the method are dropped; unknown names are errors with the method's span.

### Investigation targets
**Required** (read before coding):
- `crates/wireql-macros/src/schema.rs:19` — attribute-macro structure and error spans
- hooks emitted by task 1

## Acceptance
- [ ] Round-trip test where `User.posts`, `Post.author`, `Query.*` and `Mutation.*` come from `resolvers` blocks
- [ ] trybuild cases for each compile error in R3
- [ ] Batching test still reports `[(posts_by_author, 3), (user_by_id, 2)]`

## Done summary
#[wireql::resolvers(on, ctx)] implemented: async methods become field resolvers, context = the one reference parameter, schema args by name. trybuild cases cover unknown field, unknown arg, wrong arg type, wrong return type, non-async.

stage: plan-sync - skipped(config: planSync.enabled != true)
## Evidence
- Commits:
- Tests: cargo test -p wireql-example --test compile_fail
- PRs: