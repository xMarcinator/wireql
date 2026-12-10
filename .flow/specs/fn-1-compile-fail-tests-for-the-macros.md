# Compile-fail tests for the macros

## Goal & Context

`#[derive(Select)]` and `#[wireql::schema]` promise compile errors when a struct disagrees with the
schema or a code-first schema is invalid. Today that was only checked by hand. This spec makes those
promises automated tests, so later macro work (per-type resolvers, input objects) cannot silently
break them.

## Acceptance Criteria

- **R1:** `cargo test` runs compile-fail cases for `#[derive(Select)]` and each asserts on the error text: field not in the schema, field type differing from the schema, field needing a sub-selection without one, missing `on`. Errors: a case that unexpectedly compiles fails the test.
- **R2:** `cargo test` runs compile-fail cases for `#[wireql::schema]`: missing `#[id]`, duplicate id, unknown type, unsupported item in the module. Errors: same as R1.
- **R3:** Each suite also has one passing case, so a broken harness cannot report success. No error surface beyond R1.

## Early proof point

Task fn-1-compile-fail-tests-for-the-macros.1 validates the approach (trybuild sees the workspace crates and the generated code). If it fails, fall back to `compile_fail` doctests before continuing.

## Boundaries

- No change to macro behaviour or to error wording.
- Editor autocompletion is not covered: it cannot be asserted from a test.

## Quick commands

```bash
cargo test -p wireql-example --test compile_fail && cargo test -p blog-api --test compile_fail
```
