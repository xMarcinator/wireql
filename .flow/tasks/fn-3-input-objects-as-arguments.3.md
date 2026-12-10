---
satisfies: [R5]
---
# fn-3-input-objects-as-arguments.3 Use an input in the schema-first example and document inputs

## Description
`createPost` takes `NewPost`; README gains the input syntax, the Rust API and the wire encoding.

**Size:** S
**Files:** `example/schema.wql`, `example/src/lib.rs`, `example/src/main.rs`, `example/tests/roundtrip.rs`, `README.md`
**Touches:** [example/**, README.md]

### Approach
- Update the byte counts quoted in README if the example request changes.

### Investigation targets
**Required** (read before coding):
- `example/schema.wql`
- `README.md` — wire format and 'Not done yet' sections

## Acceptance
- [ ] `cargo test -p wireql-example` and `cargo run -q -p wireql-example` pass
- [ ] README no longer lists struct-typed arguments as not done

## Done summary
Both examples take NewPost for createPost; README documents the syntax, the Rust API and the wire encoding. Deviation from the spec example: list fields cannot have a default (= []), they are made optional with ?.

stage: plan-sync - skipped(config: planSync.enabled != true)
## Evidence
- Commits:
- Tests: cargo test --workspace
- PRs: