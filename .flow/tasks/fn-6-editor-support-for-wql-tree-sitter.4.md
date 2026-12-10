---
satisfies: [R5]
---
# fn-6-editor-support-for-wql-tree-sitter.4 Language server: hover and go-to-definition

## Description
Resolve the name under the cursor through the span table.

**Size:** S
**Files:** `crates/wireql-lsp/src/lib.rs`, `crates/wireql-lsp/src/main.rs`, `crates/wireql-lsp/tests/*.rs`
**Touches:** [crates/wireql-lsp/**]

### Approach
- Works only when the file parses; otherwise return nothing.
- Hover text is the declaration's source text.

### Investigation targets
**Required** (read before coding):
- span table from task 1
- server from task 3

## Acceptance
- [ ] Unit tests for R5 including scalar and unknown-name cases
- [ ] `cargo test -p wireql-lsp` passes

## Done summary
hover (declaration text as wql markdown) and go-to-definition (name range) on type references, union variants and declaration names; token fallback inside an item that does not parse. Protocol test drives a whole session through serve().

stage: plan-sync - skipped(config: planSync.enabled != true)
## Evidence
- Commits:
- Tests: cargo test -p wireql-lsp
- PRs: