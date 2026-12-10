---
satisfies: [R2]
---
# fn-6-editor-support-for-wql-tree-sitter.2 tree-sitter grammar and highlight queries

## Description
A standalone tree-sitter grammar for `.wql` with corpus tests and setup notes for Neovim and Helix.

**Size:** M
**Files:** `editors/tree-sitter-wql/grammar.js`, `editors/tree-sitter-wql/queries/highlights.scm`, `editors/tree-sitter-wql/test/corpus/*.txt`, `editors/tree-sitter-wql/package.json`, `editors/README.md`
**Touches:** [editors/tree-sitter-wql/**, editors/README.md]

### Approach
- `tree-sitter-cli` as a dev dependency via pnpm; commit the generated `src/parser.c` as tree-sitter grammars do.
- Take the syntax from the parser, not from the README.
- A script parses every `.wql` in the repo and fails on error nodes.

### Investigation targets
**Required** (read before coding):
- `crates/wireql-schema/src/parser.rs:176-260` — the grammar as implemented
- `example/schema.wql`, `example-code-first/api/schema.wql`

## Acceptance
- [ ] `npx tree-sitter test` passes
- [ ] Both repository schemas parse without error nodes
- [ ] `npx tree-sitter highlight example/schema.wql` shows distinct captures for each class in R2

## Done summary
editors/tree-sitter-wql: grammar.js (incl. input), queries/highlights.scm, 4 corpus tests, check-repo-schemas.js; generated src/parser.c committed-ready. tree-sitter test: 4/4; both repo .wql files parse with no error nodes; highlight query yields 13 distinct capture classes on example/schema.wql. 'tree-sitter highlight' itself not run: it needs a user-level config file outside the repo; captures were checked with 'tree-sitter query'.

stage: plan-sync - skipped(config: planSync.enabled != true)
## Evidence
- Commits:
- Tests: npx tree-sitter test, npm run check
- PRs: