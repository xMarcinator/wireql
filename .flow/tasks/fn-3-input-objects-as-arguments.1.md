---
satisfies: [R1, R2]
---
# fn-3-input-objects-as-arguments.1 Inputs in the schema, the wire format and the text form

## Description
Schema model, parser, validation, and request encode/decode/text for input values.

**Size:** M
**Files:** `crates/wireql-schema/src/lib.rs`, `crates/wireql-schema/src/parser.rs`, `crates/wireql-core/src/value.rs`, `crates/wireql-core/src/query.rs`
**Touches:** [crates/wireql-schema/src/**, crates/wireql-core/src/**]

### Approach
- Add `Kind::Input(usize)` and `Schema::inputs`; argument validation moves from `is_leaf` to a new 'valid as argument' check.
- Reuse `Value::Object` for input values and the existing depth counter and `count()` guard on decode.
- Write the decode-rejection tests first; each must fail by assertion before the decoder exists.

### Investigation targets
**Required** (read before coding):
- `crates/wireql-schema/src/parser.rs:176` — `items`, where a new keyword is added
- `crates/wireql-schema/src/parser.rs:285` — type resolution and argument checks
- `crates/wireql-core/src/query.rs:104` — `check_args`
- `crates/wireql-core/src/value.rs:190` — `write_leaf`/`read_leaf`

## Acceptance
- [ ] Parser tests for every error in R1
- [ ] Round-trip and rejection tests for every case in R2
- [ ] `cargo test -p wireql-schema -p wireql-core` passes

## Done summary
Schema: input items, Kind::Input, Type::is_input, recursion and placement checks. Core: Value::Input, check/write/read through arguments, text form. Tests for every R1 and R2 case. The depth-limit clause of R2 has no case: inputs cannot be recursive, so the schema bounds nesting.

stage: plan-sync - skipped(config: planSync.enabled != true)
## Evidence
- Commits:
- Tests: cargo test -p wireql-schema -p wireql-core
- PRs: