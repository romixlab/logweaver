# logweaver_benchmarks

Benchmarks of logweaver: per-call latency on the calling thread, measured as Quill's logger benchmarks do.

Part of [logweaver](https://github.com/romixlab/logweaver); see its README for the whole picture.

```sh
cargo bench -p logweaver_benchmarks --bench marks
```

| Bench | Measures |
|---|---|
| `marks` | The cost limits of `logweaver_marks`. It prints a report and fails when a limit is missed. |
| `tracing` | The same limits for the subscriber of `logweaver_tracing`: an `info_span!` entered and closed. |
| `tracing_layer` | The same spans, frames and allocations for its layer, `layer()`, on a Registry with the marks' layer alone. Its limits are the subscriber's. |
| `log` | Quill's message through `log::info!` and `logweaver_log`, formatted and as key-values, next to `info!` and `tracing`'s `info!` on the subscriber. The four run in one process, so a loaded machine slows each alike. |
| `tracing_floor` | An `info_span!` in `tracing` stacks that record nothing, beside the subscriber and both forms of the layer. Its lines have no limit. |
| `start` | A program that runs for one line in its standard place: its time and the bytes it adds after 10 to 5,000 runs. |

The limited benches time:

- a mark, a span or an async span with marking off;
- a span and an async span with marking on, on one thread and four at once;
- a frame's share of a 60 Hz frame, and Quill's message through `info!`;
- the allocations of a warm frame.

Each record a measurement makes must be handed on by the drain thread or dropped and counted on a full thread buffer. A buffer fills when the drain thread is away longer than the calls take to fill it, as on a loaded host. The line "records lost" shows how long the drain was away at most and how fast a buffer fills. It fails on a record neither handed on nor counted, and on a drop from a buffer that was not full.

The benches turn the byte budgets per target off (`set_target_budget(None)`): they measure the cost of a record, and one target makes all of their records.

`tracing_floor`'s stacks are a Registry with a no-op layer, with a per-layer filter and with a global filter, and the layer as `layer()` and as `layer_own_filter()`. Each stack runs in a process of its own, as its default. A Registry alone is left out: it frees a span only under a layer.
