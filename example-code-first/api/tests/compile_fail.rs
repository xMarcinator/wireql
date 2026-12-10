//! `#[wireql::schema]` must reject invalid schemas at compile time.
//! Regenerate the expected errors with `TRYBUILD=overwrite cargo test -p blog-api --test compile_fail`.

#[test]
fn schema_macro() {
    let t = trybuild::TestCases::new();
    t.pass("tests/ui/pass.rs");
    t.compile_fail("tests/ui/missing_id.rs");
    t.compile_fail("tests/ui/duplicate_id.rs");
    t.compile_fail("tests/ui/unknown_type.rs");
    t.compile_fail("tests/ui/unsupported_item.rs");
    t.compile_fail("tests/ui/input_missing_id.rs");
    t.compile_fail("tests/ui/input_holds_struct.rs");
}
