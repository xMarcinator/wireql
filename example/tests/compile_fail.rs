//! `#[derive(Select)]` must reject structs that disagree with the schema.
//! Regenerate the expected errors with `TRYBUILD=overwrite cargo test -p wireql-example --test compile_fail`.

#[test]
fn derive_select() {
    let t = trybuild::TestCases::new();
    t.pass("tests/ui/pass.rs");
    t.compile_fail("tests/ui/unknown_field.rs");
    t.compile_fail("tests/ui/wrong_type.rs");
    t.compile_fail("tests/ui/needs_selection.rs");
    t.compile_fail("tests/ui/missing_on.rs");
}

#[test]
fn per_type_resolvers() {
    let t = trybuild::TestCases::new();
    t.pass("tests/ui/res_pass.rs");
    t.compile_fail("tests/ui/missing_resolver.rs");
    t.compile_fail("tests/ui/obj_*.rs");
    t.compile_fail("tests/ui/res_unknown_field.rs");
    t.compile_fail("tests/ui/res_unknown_arg.rs");
    t.compile_fail("tests/ui/res_wrong_arg_type.rs");
    t.compile_fail("tests/ui/res_wrong_return.rs");
    t.compile_fail("tests/ui/res_not_async.rs");
}
