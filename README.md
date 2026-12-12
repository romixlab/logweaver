# logweaver

[![CI](https://github.com/romixlab/logweaver/actions/workflows/ci.yml/badge.svg)](https://github.com/romixlab/logweaver/actions/workflows/ci.yml)

[![spirit level](.github/spl-badge.svg)](https://spl.vhrd.tech/tiers/big/)

Typed, crash-safe logs, spans and metrics for Rust applications, stored with [ww_tape](https://github.com/vhrdtech/ww_tape) and read on one timeline by people and agents.

logweaver is under construction. Built: the logging macros, buffers per thread, the in-process writer, the `tracing` and `log` bridges, the system sampler, the remote filter and the decoder for eventfull's timeline. Not yet: the collector, the ring and the queries.

## The idea

- **Typed records.** A log line is a call site's id, a time and its arguments as typed fields. Nothing is formatted while the application runs.
- **Files that describe themselves.** A call site's definition goes into the file at its first use. A file decodes without the binary that wrote it.
- **Exact time.** Times are integer ticks of named clocks. Clocks of other processes, hosts and devices map onto one timeline with error bounds.
- **Crash safety.** A collector process holds the records an application writes, so a crash or an OOM kill of the application loses nothing it logged. Logging in the application's own process is the simpler option.
- **Logs, spans and metrics together.** Spans join across processes by W3C trace context; metrics are series beside the logs.
- **For people and agents.** A timeline for people; compact queries for agents.
- **Libraries' logs on the same timeline.** `logweaver_tracing` records `tracing` and `logweaver_log` records `log`, the two facades libraries log through. The marks macros stay the fast path for the application's own code.

## Crates

<!-- spirit-level:crates -->
| Crate | Layer | Description |
|---|---|---|
| [`logweaver_core`](crates/logweaver_core) | contract | The contract of logweaver: callsite definitions, levels, records and trace ids as saved data, with no I/O |
| [`logweaver_remote_api`](crates/logweaver_remote_api) | contract | The WireWeaver API of logweaver's remote filter: what tools and agents link to read and replace a process's filter |
| [`logweaver_ring`](crates/logweaver_ring) | ring | The shared-memory ring between an application and its collector, which keeps what the application wrote when it crashes |
| [`logweaver`](crates/logweaver) | capture | Typed, crash-safe logging for Rust applications: records from macros, buffers per thread, written in process or to a collector |
| [`logweaver_macros`](crates/logweaver_macros) | capture | The proc macros behind logweaver_marks' error!, warn!, info!, debug!, trace!, span! and event! |
| [`logweaver_marks`](crates/logweaver_marks) | capture | The hot path of logweaver: callsite statics, span guards and instants, buffers per thread and their drain |
| [`logweaver_remote`](crates/logweaver_remote) | capture | The filter of logweaver's marks served as a WireWeaver resource, read and replaced by tools and agents |
| [`logweaver_log`](crates/logweaver_log) | bridges | A log::Log that records the log calls of libraries as logweaver marks |
| [`logweaver_tracing`](crates/logweaver_tracing) | bridges | A tracing subscriber and layer that record the spans and events of libraries as logweaver marks |
| [`logweaver_collector`](crates/logweaver_collector) | collect | The collector of logweaver: reads applications' rings, seals their runs, records how each process ended and samples it from outside |
| [`logweaver_query`](crates/logweaver_query) | query | Queries over logged runs for people and agents: spans by duration, errors by kind, runs compared |
| [`logweaver_decoder`](crates/logweaver_decoder) | view | A run's spans, messages and fields named in eventfull's timeline, from the callsite definitions the run holds |
| [`logweaver_compile_fail`](crates/logweaver_compile_fail) | tests | Compile-fail cases of logweaver's logging macros: the calls they refuse, with the errors they give |
| [`logweaver_testkit`](crates/logweaver_testkit) | tests | Tests only: a fixed clock, fake sinks and run builders for logweaver's tests |
| [`logweaver_benchmarks`](crates/logweaver_benchmarks) | benches | Benchmarks of logweaver: per-call latency on the calling thread, measured as Quill's logger benchmarks do |
<!-- /spirit-level:crates -->

## Licence

Licensed under either of [Apache License, Version 2.0](LICENSE-APACHE) or [MIT license](LICENSE-MIT) at your option.
