fn main() {
    if let Err(e) = wireql_codegen::compile("schema.wql") {
        eprintln!("{e}");
        std::process::exit(1);
    }
}
