---
satisfies: [R1]
---
# fn-6-editor-support-for-wql-tree-sitter.1 Source ranges on schema errors and names

## Description
Give `Error` a range and record name and type-reference ranges in a side table returned by a new parse entry point.

**Size:** M
**Files:** `crates/wireql-schema/src/lib.rs`, `crates/wireql-schema/src/parser.rs`
**Touches:** [crates/wireql-schema/src/**]

### Approach
- Keep `Error`'s `Display` text and `Schema::parse` unchanged so codegen and macros are unaffected; add `Schema::parse_with_spans`.
- The lexer tracks only a line today; extend the token position to byte offset and convert to line/column at the edge.

### Investigation targets
**Required** (read before coding):
- `crates/wireql-schema/src/parser.rs:19` — `lex`
- `crates/wireql-schema/src/parser.rs:124` — `Parser`
- `crates/wireql-schema/src/parser.rs:284` — `Resolver`, where reference errors are raised
- `crates/wireql-schema/src/lib.rs:24` — `Error`

## Acceptance
- [ ] Tests assert the range of at least one lexer, parser and resolver error, and of a declaration and a reference
- [ ] A test with a multi-byte comment before the error
- [ ] `cargo test --workspace` passes with no change to existing error messages

## Done summary
Parser rewritten around Diagnostic{message, span}; wireql_schema::syntax exposes analyze (schema or first error + outline of decls and type refs), lex, Span, line_of. Schema::parse and its 'line N:' messages unchanged for callers; duplicate-id/name errors now point at the second use. Tests: lexer/parser/resolver error spans, multi-byte text, outline incl. items before an error.

stage: plan-sync - skipped(config: planSync.enabled != true)
## Evidence
- Commits:
- Tests: cargo test --workspace
- PRs: