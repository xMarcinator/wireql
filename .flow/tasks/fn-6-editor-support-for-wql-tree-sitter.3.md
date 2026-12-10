---
satisfies: [R3, R4]
---
# fn-6-editor-support-for-wql-tree-sitter.3 Language server: diagnostics and completion

## Description
A stdio LSP server with full-text sync, diagnostics from the real parser, and context-aware completion.

**Size:** M
**Files:** `crates/wireql-lsp/Cargo.toml`, `crates/wireql-lsp/src/main.rs`, `crates/wireql-lsp/src/lib.rs`, `crates/wireql-lsp/tests/*.rs`, `Cargo.toml`
**Touches:** [crates/wireql-lsp/**, Cargo.toml]

### Approach
- Keep the analysis (text in, diagnostics and completions out) in `lib.rs` as plain functions so tests need no LSP client.
- Completion context comes from the tokens before the cursor, because the text is usually invalid while typing.
- One end-to-end test drives the binary over stdio with initialize, didOpen, and reads publishDiagnostics.

### Investigation targets
**Required** (read before coding):
- span API from task 1
- `crates/wireql-schema/src/parser.rs:19` — the lexer to reuse for cursor context

## Acceptance
- [ ] Unit tests for R3 and R4, including the empty file and garbage input
- [ ] The stdio end-to-end test passes
- [ ] `cargo test -p wireql-lsp` passes

## Done summary
crates/wireql-lsp: stdio LSP (hand-rolled JSON-RPC over serde_json, full-text sync). Diagnostics from wireql_schema::syntax::analyze (first error only, UTF-16 ranges); completion from tokens before the cursor: item keywords, types that fit the position (fields vs arguments/inputs vs union variants), next free id, default literals; works in files that do not parse.

stage: plan-sync - skipped(config: planSync.enabled != true)
## Evidence
- Commits:
- Tests: cargo test -p wireql-lsp
- PRs: