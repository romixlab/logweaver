# logweaver features and roadmap

This file is the single source of truth for what logweaver does, what is broken and what is planned, for humans and AI agents alike. [CHANGELOG.md](CHANGELOG.md) records what changed and when; this file records the current state.

## How to use this file

- **Status** of each item:
  - ✅ done
  - 🚧 in progress or partially done (the note says what is missing)
  - 🐛 implemented, but with known bugs
  - 📋 planned
  - 💡 idea, not committed to
  - ❌ dropped or superseded (in [Dropped and superseded](#dropped-and-superseded))
- **IDs** (`CAP-1`, `COL-1`) are stable: never renumber or reuse one. New items take the next free number of their area. Use the ID in commit messages, CHANGELOG entries and code `TODO`s (`// TODO(CAP-3): ...`).
- **Entries** are grouped by area and sorted by ID. Each is a heading line (status, ID, slug), then at most four bullets: what it does, `Where:`, `Tested:`, `Open:`; a 🐛 adds `Bug:`.
- When finishing work, update the entry in the same commit: mark it ✅ and name the code and tests. Obsolete entries move to [Dropped and superseded](#dropped-and-superseded) with a one-line reason.

## What logweaver is

logweaver records logs, spans and metrics of Rust applications as typed records on exact clocks: GUI apps, servers and command-line tools, on PCs and phones. They are stored with [ww_tape](https://github.com/vhrdtech/ww_tape) and read on one timeline by people and by agents. Firmware logs come from other tools (defmt over WireWeaver, logring) and sit on the same timeline.

- A log line is a record: a call site's id, a time and its arguments as typed fields. The message is put together when it is read.
- A call site's definition holds its level, target, place, message, field names and types. It is written into the file at its first use, so a file decodes without the binary.
- A span is an event with a duration; its parent, causes and links are relations.
- Metrics (CPU, memory, frame time, queue depths) are series tracks of the same run.
- A crash loses at most what the process had not yet handed on: nothing, with a collector process.

## Crates

| Crate | Role |
|---|---|
| `logweaver_core` | The contract: callsite definitions, levels, records, trace ids. No I/O, no_std. |
| `logweaver_ring` | The shared-memory ring between an application and its collector. |
| `logweaver` | What an application links: macros, call sites, buffers per thread, writers. |
| `logweaver_tracing` | A `tracing` layer: libraries' events and spans as logweaver records. |
| `logweaver_collector` | The collector: rings read, runs sealed, the end of a process recorded, metrics sampled from outside. |
| `logweaver_query` | Queries over runs for people and agents. |
| `logweaver_testkit` | Tests only: a fixed clock, fake sinks, run builders. |
| `logweaver_benchmarks` | Per-call latency, measured as Quill's logger benchmarks do. |

## CORE: the contract

### 📋 CORE-1 callsite-definition
- A call site's definition: level, target, file and line, message template, field names and their shrink_wrap types. Saved data on wire_weaver's evolution rules, with an API snapshot.

### 📋 CORE-2 record-shape
- A record: the call site's id, a time in ticks of the run's clock, the encoded arguments. The id is the call site's static, numbered without a lookup.

### 📋 CORE-3 trace-ids
- W3C trace context on spans: the trace id, the span's own id and its parent's, stored so that runs of different processes join by value. Uses wire_weaver's `ww_trace_context` types.

### 📋 CORE-4 levels-and-targets
- Levels, targets and the filter that selects them at run time, the same for the macros and the `tracing` layer.

## CAP: capture in the application

### 📋 CAP-1 logging-macros
- `error!` to `trace!`, `span!` and `event!` with named fields. Each call site is a static; its first hit registers the definition, later hits cost one atomic load. They live in a proc-macro crate `logweaver_macros`, which lands with its first macro and a compile-fail test crate.

### 📋 CAP-2 thread-buffers
- Records are encoded into a buffer of the calling thread: no shared lock on the hot path. Full buffers go to the writer.

### 📋 CAP-3 tsc-clock
- Times are read from the CPU's time-stamp counter where it is invariant. A clock map, kept up to date off the hot path, maps them to the monotonic clock. Elsewhere the monotonic clock is read directly.

### 📋 CAP-4 in-process-writer
- The buffers go to a run in a ww_tape store from a thread of the application. Bytes handed to the system survive a crash of the process.

### 📋 CAP-5 ring-writer
- The buffers go into a collector's ring (RING-1) instead: a crash loses nothing that was written.

### 📋 CAP-6 metrics-tracks
- Series tracks of the process's own metrics: CPU time, resident memory, allocator counters, queue depths, frame times.

### 📋 CAP-7 redaction
- Fields marked secret or private are dropped or hashed before a record leaves the process, per field and per call site.

### 📋 CAP-8 tracing-layer
- `logweaver_tracing`: a `tracing` layer mapping each callsite's metadata to a definition and its fields to typed arguments.

## RING: application to collector

### 📋 RING-1 shared-ring
- A ring in shared memory: the application writes records, the collector reads them. A lock held by the writer tells the collector when it died. A futex wakes the collector.

## COL: the collector

### 📋 COL-1 collector-runs
- Reads the rings of one or more applications and writes each one's run.

### 📋 COL-2 process-end
- Records how a process ended: exit status, signal, OOM kill (cgroup `memory.events`), core dump place, its last metrics.

### 📋 COL-3 outside-metrics
- Samples a process's CPU, memory and I/O from outside, so the samples continue while it hangs.

### 📋 COL-4 collector-oom
- The collector survives memory pressure: fixed memory use, a low OOM score in its systemd unit.

### 📋 COL-5 upload
- Uploads sealed blocks as they are written, or whole pieces, and resumes where an upload stopped.

### 📋 COL-6 retention
- One piece per period (a day by default, a setting); pieces older than a setting are deleted.

## QRY: queries

### 📋 QRY-1 span-queries
- Spans over a duration by call site; time spent per call site and per thread.

### 📋 QRY-2 error-overview
- Errors and warnings grouped by call site and by kind, with counts and first and last times.

### 📋 QRY-3 run-diff
- What differs between two runs: call sites seen in one only, counts, durations.

### 📋 QRY-4 agent-tools
- The queries as a command-line tool with text and JSON output, and as an MCP server.

### 💡 QRY-5 text-search
- Search over dynamic strings (error messages, paths): an index or a summary per chunk.

## PROP: across processes and hosts

### 📋 PROP-1 context-carriers
- Trace context carried in HTTP headers, WireWeaver requests, the `TRACEPARENT` environment variable for child processes, and a field of queue messages.

### 📋 PROP-2 remote-parents
- Runs of several processes read together: a span joins its remote parent by id; fan-in as links.

### 📋 PROP-3 clock-alignment
- A request and its response give an offset between two hosts' clocks with an error bound; the pairs make a clock map between the runs.

## BENCH: benchmarks

### 📋 BENCH-1 call-latency
- Latency of one log call on the calling thread at p50 to p99.9, with one and four threads. The message is the one Quill's logger benchmarks use.

## BUILD: build and tooling

### ✅ BUILD-1 workspace
- The workspace, its crate map and layers, spirit_level at the big tier with the ai add-on, the just recipes and CI.
- Where: `Cargo.toml`, `spirit_level.toml`, `justfile`, `.github/workflows/ci.yml`.

## Dropped and superseded

None yet.
