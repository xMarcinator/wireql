# Editor support for .wql: tree-sitter, language server, VS Code

## Goal & Context

Schema-first users write `.wql` files as plain text: no colours, and mistakes surface only when
`cargo build` runs the build script. This spec gives `.wql` highlighting and live hints. VS Code is
the first editor; the tree-sitter grammar serves Neovim, Helix, Zed and GitHub.

## Architecture & Data Models

```mermaid
flowchart LR
  P[wireql-schema parser<br/>with spans] --> L[wireql-lsp binary]
  L -->|LSP stdio| V[VS Code extension]
  L -->|LSP stdio| O[other LSP editors]
  T[tree-sitter-wql grammar<br/>+ highlight queries] --> N[Neovim / Helix / Zed]
  M[TextMate grammar] --> V
```

- The language server reuses the real parser, so its diagnostics are exactly the errors the build would give. The parser gains positions (line and column ranges) on errors and on every declared and referenced name.
- VS Code does not highlight with tree-sitter, so the extension ships a TextMate grammar; the tree-sitter grammar is the highlighter for the other editors. Both cover the same syntax, including `input`.

## Acceptance Criteria

- **R1:** Every schema error carries a source range, and a parsed schema exposes the range of each declaration name and each type reference. Errors: positions are correct for multi-byte characters in comments and strings (columns in UTF-16 units for LSP).
- **R2:** The tree-sitter grammar parses every `.wql` file in the repository with no error nodes and its highlight queries distinguish keywords, type names, field names, ids, scalars, literals and comments. Errors: an invalid file yields an `ERROR` node but still highlights the rest.
- **R3:** The language server publishes diagnostics on open and change, cleared when the file becomes valid. Errors: unparseable text never crashes the server; an empty file gives no diagnostics.
- **R4:** Completion offers keywords at item position, scalars and declared types at type position, and the next free id at id position. No error surface beyond R3.
- **R5:** Hover on a type reference shows its declaration; go-to-definition jumps to it. Errors: on a scalar or unknown name both return nothing.
- **R6:** The VS Code extension highlights `.wql`, handles comments and brackets, and starts the language server. Errors: server binary not found shows one actionable message and highlighting still works.

## Early proof point

Task fn-6-editor-support-for-wql-tree-sitter.1 validates that the existing parser can carry positions without a rewrite. If it cannot, re-evaluate (separate lossless parser for the editor) before the language server tasks.

## Boundaries

- Diagnostics report the first error only, as the parser stops there; error recovery is not added.
- No formatter, rename, or breaking-change detection against a previous schema version.
- No highlighting of the request text form.
- The extension is not published to a marketplace; it is built and installed locally.
- No editor configuration files are written outside this repository.

## Quick commands

```bash
cargo test -p wireql-schema -p wireql-lsp && (cd editors/tree-sitter-wql && npx tree-sitter test)
```
