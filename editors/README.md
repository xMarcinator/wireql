# Editor support for `.wql`

Three pieces, usable on their own:

| Directory | What | For |
|---|---|---|
| [`../crates/wireql-lsp`](../crates/wireql-lsp) | Language server: errors, completion, hover, go to definition | any editor with an LSP client |
| [`vscode`](vscode) | VS Code extension: highlighting, brackets and comments, and a client for the language server | VS Code |
| [`tree-sitter-wql`](tree-sitter-wql) | tree-sitter grammar and highlight queries | Neovim, Helix, Zed and others |

## Language server

```bash
cargo install --path crates/wireql-lsp
```

`wireql-lsp` talks the Language Server Protocol on stdin and stdout and takes
no arguments.

- **Errors** come from the parser the code generator uses, so the editor
  shows what a build would stop on. That parser stops at the first error:
  there is one diagnostic at a time.
- **Completion**: `struct`/`enum`/`union`/`input`/`query`/`mutation`/`subscription` at the
  top level; in type position the types that fit there (a field can return a
  struct or a union but not an input; an argument the other way round; a
  union variant only structs); where an id goes, the next free one.
- **Hover** on a type name shows its declaration. **Go to definition** jumps
  to it. Both work on references, union variants and the declared name.

It reads one file at a time, which is all a wireql schema is. Field and
argument names have no hover or definition: nothing in a schema refers to them.

## VS Code

The extension is not on the marketplace. Build and install it from this
repository:

```bash
cd editors/vscode && npm install && npm run package
```

```bash
code --install-extension editors/vscode/wireql-0.1.0.vsix
```

Highlighting works at once. Errors, completion, hover and go to definition
need `wireql-lsp` on `PATH`, or its location in the `wireql.server.path`
setting. If it cannot be started, the extension says so and highlighting
keeps working. **wireql: Restart language server** in the command palette
picks up a rebuilt server.

`npm test` checks the highlighting grammar against sample lines and the
schemas in this repository.

## tree-sitter

```bash
cd editors/tree-sitter-wql && npm install && npm test
```

`npm run check` parses every `.wql` file in the repository and fails on an
error node. The generated parser is in `src/`; run `npm run generate` after
changing `grammar.js`.

Neovim (nvim-treesitter), as an example:

```lua
require("nvim-treesitter.parsers").get_parser_configs().wql = {
  install_info = { url = "/path/to/wireql/editors/tree-sitter-wql", files = { "src/parser.c" } },
  filetype = "wql",
}
vim.filetype.add({ extension = { wql = "wql" } })
-- and copy queries/highlights.scm to ~/.config/nvim/queries/wql/highlights.scm

-- The language server:
vim.api.nvim_create_autocmd("FileType", {
  pattern = "wql",
  callback = function() vim.lsp.start({ name = "wireql", cmd = { "wireql-lsp" } }) end,
})
```

The grammar follows `crates/wireql-schema/src/parser.rs`, which stays the
authority on what a valid schema is.
