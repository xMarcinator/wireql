//! Keeps `schema.wql` in step with the Rust definition.
//!
//! The file is an export, not an input: other tools and other languages can
//! read it, and its diff shows every API change in review. When the test
//! fails after an intended change, regenerate the file:
//!
//!     UPDATE_SCHEMA=1 cargo test -p blog-api

#[test]
fn exported_schema_is_current() {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/schema.wql");
    let current = format!("{}\n", blog_api::SCHEMA_SOURCE);
    if std::env::var_os("UPDATE_SCHEMA").is_some() {
        std::fs::write(path, &current).unwrap();
    }
    let on_disk = std::fs::read_to_string(path).unwrap_or_default();
    assert_eq!(on_disk, current, "schema.wql is out of date; run: UPDATE_SCHEMA=1 cargo test -p blog-api");
}
