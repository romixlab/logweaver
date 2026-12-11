# logweaver_benchmarks

Benchmarks of logweaver: per-call latency on the calling thread, measured as Quill's logger benchmarks do.

Part of [logweaver](https://github.com/romixlab/logweaver); see its README for the whole picture.

`cargo bench -p logweaver_benchmarks --bench marks` measures the cost limits of `logweaver_marks`. It times a mark with marking off and a span with marking on (one thread and four at once). It also times a frame's share of a 60 Hz frame and Quill's message through `info!`, and counts a warm frame's allocations. It prints a report and fails when a limit is missed.

The benches turn the byte budgets per target off (`set_target_budget(None)`): they measure the cost of a record, and one target makes all of their records.

`cargo bench -p logweaver_benchmarks --bench tracing` measures the same limits for `logweaver_tracing`: an `info_span!` entered and closed with the subscriber off, and on one thread and four at once.
