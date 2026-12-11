# logweaver_compile_fail

Compile-fail cases of the logging macros of `logweaver_marks`. Each case in `tests/cases` is a call the macros must refuse; its `.stderr` file holds the error.

Run them with `cargo nextest run -p logweaver_compile_fail`. After a deliberate change of an error, `TRYBUILD=overwrite` writes the new `.stderr` files.

Part of [logweaver](https://github.com/romixlab/logweaver); see its README for the whole picture.
