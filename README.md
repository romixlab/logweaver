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

## Getting started in an application

An application links `logweaver` for the run, `logweaver_marks` for the logging macros, and `exact_units` for the keep time. Add `logweaver_tracing` when the application or its libraries log through `tracing`, and `logweaver_log` when they log through `log`:

```toml
[dependencies]
logweaver = { git = "https://github.com/romixlab/logweaver" }
exact_units = { git = "https://github.com/romixlab/exact_units" }
logweaver_marks = { git = "https://github.com/romixlab/logweaver" }
logweaver_tracing = { git = "https://github.com/romixlab/logweaver" }
logweaver_log = { git = "https://github.com/romixlab/logweaver" }
```

Write the URLs in this https form. The eventfull crates under `logweaver` name `logweaver_marks` by the same URL, so Cargo builds one copy of it. Another form, such as an ssh URL, makes Cargo build two copies, and the writer drains buffers that no macro fills.

One call starts the logging, and the guard it returns ends it:

```rust
use exact_units::Secs;
use logweaver::files::Keep;
use logweaver_marks::{Filter, Level, info};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let logging = logweaver::setup!("logs/app")
        .default_filter(Filter::up_to(Level::Info))
        .keep(Keep { age_max: Some(Secs::new(14 * 86_400)), ..Keep::default() })
        .start()?;
    info!("started");
    logging.finish()?;
    Ok(())
}
```

The `setup!` macro names the run's producer after the application's own package and version. The `start` method opens the project `logs/app`, a folder of piece files with one piece for each day. It creates the project when it does not exist, but its parent folder must exist. It then begins a run in the project. The `keep` call deletes pieces whose last record is older than 14 days; without it, every piece stays.

A thread drains the logging buffers into the run every 10 ms:

```mermaid
flowchart LR
    marks["logweaver_marks macros"] --> buffers["a buffer per thread"]
    tracing["tracing, through logweaver_tracing"] --> buffers
    log["log, through logweaver_log"] --> buffers
    buffers -- "drain thread, every 10 ms" --> writer["writer"]
    writer --> run["run in the project logs/app"]
    guard["Logging guard"] -. "finish or drop: last drain, close" .-> writer
```

The filter comes from the `LOGWEAVER_LOG` environment variable, such as `LOGWEAVER_LOG=info,ww_tape=debug`; `default_filter` applies when it is not set. Without a default, nothing is recorded until the variable selects something. The `Setup` builder also sets the drain period, the writer's settings, and a probe of the process's CPU and memory.

The `finish` method drains a last time, closes the run, and returns the first error the run met. Dropping the guard does the same, and `logweaver::take_drop_failure` returns what went wrong then. For the defaults alone, `logweaver::start!("logs/app")?` is the whole call.

### Echo records to stdout for journald

A service under systemd keeps its records in the run, and `journalctl` still reads its log. The setup's echo writes the records at a level and above to stdout, one text line each:

```rust
use logweaver::Echo;
use logweaver_marks::{Filter, Level, warn};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let logging = logweaver::setup!("logs/app")
        .default_filter(Filter::up_to(Level::Debug))
        .echo(Echo::stdout(Level::Info).priority(true))
        .start()?;
    warn!("unit {unit} overdue", unit: u64 = 7, doing = "pass 2");
    logging.finish()?;
    Ok(())
}
```

The line reads `<4>WARN app::units: unit 7 overdue doing="pass 2"`. The `<4>` prefix is the syslog priority, which journald reads and strips, so `journalctl -p warning` selects by level; drop `priority(true)` for a terminal. The echo sees only what the filter records, and its own level narrows that. Spans are left out unless `spans(true)` asks for them.

The drain thread formats the lines into a queue of 64 KiB, and a thread of the echo's own writes them to stdout. A slow stdout never holds up a logging thread or the drain. When the queue is full, the line is lost and counted in the run's loss track, as an `Echo` loss. At the end, the guard waits up to one second for stdout to take the queued lines; `queue_max` and `end_wait` change both limits. `Echo::to` writes into any other output.

The guides:

- [Record work with spans](docs/spans.md): spans on one thread and async spans, which cross `.await` and threads and end with an outcome; traces across processes.
- [Cut and keep logs by day](docs/logs-per-day.md): the pieces and the cut and keep policies; two processes of one application starting together.
- [Query runs](docs/queries.md): time per callsite and thread, long spans, errors and warnings, and the difference between two runs.

The bridges install beside the setup:

- For `tracing`, add `logweaver_tracing::layer()` to the application's subscriber stack, next to `fmt` and any other layers. With an `EnvFilter` in the same stack, two filters decide what is printed and recorded; the [`logweaver_tracing` README](crates/logweaver_tracing/README.md) shows both stack shapes.
- For `log`, call `logweaver_log::init()` once.

The setup does not install the bridges itself. An application that already has a `tracing` stack adds the layer to that stack, which a setup call could not do for it.

## Crates

<!-- spirit-level:crates -->
| Crate | Layer | Description |
|---|---|---|
| [`logweaver_answer`](crates/logweaver_answer) | contract | Questions about logs and their answers as saved types, so one PC can ask another |
| [`logweaver_core`](crates/logweaver_core) | contract | The contract of logweaver: callsite definitions, levels, records and trace ids as saved data, with no I/O |
| [`logweaver_redact`](crates/logweaver_redact) | contract | Private values of log records replaced for a reader or an export: dropped, hashed or shown as a shape |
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
| [`logweaver_cli`](crates/logweaver_cli) | cli | The logweaver command: why something failed, the lines, errors, runs and changes around it, from this PC's logs |
| [`logweaver_cli_args`](crates/logweaver_cli_args) | cli | The arguments of the logweaver command as clap types: each command's window, filter and limits |
| [`logweaver_words`](crates/logweaver_words) | cli | Questions about logs read from command arguments, and their answers written as text or JSON lines |
| [`logweaver_decoder`](crates/logweaver_decoder) | view | A run's spans, messages and fields named in eventfull's timeline, from the callsite definitions the run holds |
| [`logweaver_compile_fail`](crates/logweaver_compile_fail) | tests | Compile-fail cases of logweaver's logging macros: the calls they refuse, with the errors they give |
| [`logweaver_testkit`](crates/logweaver_testkit) | tests | Tests only: a fixed clock, fake sinks and run builders for logweaver's tests |
| [`logweaver_benchmarks`](crates/logweaver_benchmarks) | benches | Benchmarks of logweaver: per-call latency on the calling thread, measured as Quill's logger benchmarks do |
<!-- /spirit-level:crates -->

## Licence

Licensed under either of [Apache License, Version 2.0](LICENSE-APACHE) or [MIT license](LICENSE-MIT) at your option.
