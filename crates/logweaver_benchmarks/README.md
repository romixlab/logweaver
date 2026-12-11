# logweaver_benchmarks

Benchmarks of logweaver: per-call latency on the calling thread, measured as Quill's logger benchmarks do.

Part of [logweaver](https://github.com/romixlab/logweaver); see its README for the whole picture.

`cargo bench -p logweaver_benchmarks --bench marks` measures the cost limits of `logweaver_marks`. It times a mark with marking off and a span with marking on (one thread and four at once), and counts a warm frame's allocations. It prints a report and fails when a limit is missed.
