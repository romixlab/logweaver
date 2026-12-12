# logweaver_benchmarks

Benchmarks of logweaver: per-call latency on the calling thread, measured as Quill's logger benchmarks do.

Part of [logweaver](https://github.com/romixlab/logweaver); see its README for the whole picture.

Each bench prints a report and fails when a limit is missed:

- `cargo bench -p logweaver_benchmarks --bench marks` measures the cost limits of `logweaver_marks`. It times a mark with marking off and a span with marking on (one thread and four at once). It also times a frame's share of a 60 Hz frame and Quill's message through `info!`, and counts a warm frame's allocations.
- `--bench tracing` measures the same limits for `logweaver_tracing`: an `info_span!` entered and closed with the subscriber off, and on one thread and four at once.
- `--bench tracing_layer` measures the same spans, frames, and allocations for the layer form of `logweaver_tracing`, on a Registry with the marks' layer alone. Its limits are the subscriber's.
- `--bench log` measures Quill's message through `log::info!` and `logweaver_log`, formatted and as key-values, next to `info!` and `tracing`'s `info!` on the subscriber. The four run in one process, so a loaded machine slows each alike.

Each record a measurement makes must be handed on by the drain thread or dropped and counted on a full thread buffer. A buffer fills when the drain thread is away longer than the calls take to fill it, as on a loaded host. The line "records lost" shows how long the drain was away at most and how fast a buffer fills. It fails on a record neither handed on nor counted, and on a drop from a buffer that was not full.

The benches turn the byte budgets per target off (`set_target_budget(None)`): they measure the cost of a record, and one target makes all of their records.
