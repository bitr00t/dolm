//! The ways text could get printed, logged or serialized, each of which
//! must not compile. One file per pattern in `tests/ui/fail`, with the
//! compiler's error next to it. `tests/ui/pass` has what stays allowed.
//!
//! The expected errors come from the compiler, so a new Rust release can
//! change their wording. Regenerate them with `TRYBUILD=overwrite cargo test
//! -p dolm-core --test compile_fail` and check the diff: every file must
//! still fail for the reason its comment gives.

#[test]
fn text_doesnt_leak_through_formatting() {
    let t = trybuild::TestCases::new();
    t.compile_fail("tests/ui/fail/*.rs");
    t.pass("tests/ui/pass/*.rs");
}
