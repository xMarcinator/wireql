//! `wireql-lsp`: speaks the Language Server Protocol on stdin and stdout.
//! Editors start it; it takes no arguments.

fn main() -> std::io::Result<()> {
    let stdin = std::io::stdin();
    let stdout = std::io::stdout();
    wireql_lsp::serve(&mut stdin.lock(), &mut stdout.lock())
}
