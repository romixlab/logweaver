//! The calls the logging macros refuse, each with the error it must give.

/// Every case in `tests/cases` fails to compile with the error in its `.stderr` file.
#[test]
fn refused_calls() {
    trybuild::TestCases::new().compile_fail("tests/cases/*.rs");
}
