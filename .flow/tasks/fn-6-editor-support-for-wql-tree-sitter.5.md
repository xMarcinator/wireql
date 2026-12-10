---
satisfies: [R6]
---
# fn-6-editor-support-for-wql-tree-sitter.5 VS Code extension

## Description
Extension with a TextMate grammar, language configuration and an LSP client that launches `wireql-lsp`.

**Size:** M
**Files:** `editors/vscode/package.json`, `editors/vscode/syntaxes/wql.tmLanguage.json`, `editors/vscode/language-configuration.json`, `editors/vscode/src/extension.ts`, `editors/README.md`
**Touches:** [editors/vscode/**, editors/README.md]

### Approach
- Server path: setting `wireql.server.path`, else `wireql-lsp` on PATH.
- Grammar test: tokenize `example/schema.wql` with `vscode-textmate` in a node test and assert scopes.
- README gives the local install steps (`cargo install --path crates/wireql-lsp`, `vsce package`, install the .vsix).

### Investigation targets
**Required** (read before coding):
- `editors/tree-sitter-wql/queries/highlights.scm` — the token classes to match
- `example/schema.wql`

## Acceptance
- [ ] Extension compiles and packages to a .vsix
- [ ] Grammar tokenization test passes
- [ ] Missing server shows one message; highlighting unaffected (checked in an Extension Development Host or stated as not run)

## Done summary
editors/vscode: TextMate grammar, language configuration, LSP client (setting wireql.server.path, restart command, warning when the server cannot start). Grammar test via vscode-textmate passes; vsce package builds a .vsix with vscode-languageclient bundled; the real wireql-lsp binary answered initialize/didOpen/shutdown over stdio. Not done: loading the extension in a running VS Code.

stage: plan-sync - skipped(config: planSync.enabled != true)
## Evidence
- Commits:
- Tests: npm test (editors/vscode), npm run package
- PRs: