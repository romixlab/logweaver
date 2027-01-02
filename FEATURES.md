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
| `logweaver_marks` | The hot path: callsite statics, span guards, instants, buffers per thread, the drain, the logging macros. Std only; no ww_tape, no eventfull. |
| `logweaver_macros` | The proc macros behind the logging macros of `logweaver_marks`. |
| `logweaver_ring` | The shared-memory ring between an application and its collector. |
| `logweaver` | What an application links: macros, call sites, buffers per thread, writers. |
| `logweaver_tracing` | A `tracing` layer: libraries' events and spans as logweaver records. |
| `logweaver_log` | A `log::Log`: libraries' `log` records as logweaver records. |
| `logweaver_remote_api` | The remote filter's WireWeaver API, which tools and agents link. |
| `logweaver_remote` | The marks' filter served over WireWeaver: read and replaced from outside the process. |
| `logweaver_collector` | The collector: rings read, runs sealed, the end of a process recorded, metrics sampled from outside. |
| `logweaver_answer` | Questions about logs and their answers, as types that travel between PCs. |
| `logweaver_redact` | Private values replaced for a reader or an export: dropped, hashed or shown as a shape. |
| `logweaver_query` | Queries over runs for people and agents. |
| `logweaver_cli_args`, `logweaver_words`, `logweaver_cli` | The `logweaver` command, its arguments, and the words of its questions and answers. |
| `logweaver_compile_fail` | Tests only: the calls the logging macros refuse, with their errors. |
| `logweaver_testkit` | Tests only: an allocator that counts each thread's allocations; later a fixed clock and run builders. |
| `logweaver_benchmarks` | Per-call latency, measured as Quill's logger benchmarks do. |

## CORE: the contract

### ✅ CORE-1 callsite-definition
- A call site's definition, saved once per run. It holds the id (from 1, in order of first mark), name, kind, level, target, file, line and message. Up to 32 fields follow as (name, `ArgKind`). Its shape follows `logweaver_marks::Callsite`; the writer (CAP-4) converts one into the other.
- Where: `CallsiteDef` in `crates/logweaver_core/src/callsite.rs`; wire line w1; each release saves its snapshot in `api_snapshots/` (`just release-files`).
- Tested: `crates/logweaver_core/tests/it/wire.rs` (round trips, refused ids and fields), `tests/it/evolution.rs` (the source against the newest released snapshot).

### ✅ CORE-2 record-shape
- A record holds its call site's id, start and end in ticks of the run's clock, the thread and the record's number on it. Then come depth, an optional cause, a flag for lost arguments, and the arguments as marks encodes them. Each argument carries a tag (field, kind), so a reader splits them without the definition (`Args`).
- Where: `Record` in `crates/logweaver_core/src/record.rs`, `Args` in `src/args.rs`.
- Tested: `crates/logweaver_core/tests/it/wire.rs`, `tests/it/args.rs` (every kind, unknown kinds, cut and non-UTF-8 values).

### ✅ CORE-3 trace-ids
- W3C trace context on spans: the trace id, the span's own id and its parent's, stored so that runs of different processes join by value. Uses wire_weaver's `ww_trace_context` types.
- A span's id is its mark id XOR a random key of the process, so it costs a mark nothing. The run stores the key (`SpanIds`) on the track `logweaver.span_ids`. A span starts a trace (`Marker::new_trace`) or continues one (`trace_parent`). Only such a span records its trace (`SpanTrace`); the spans nested in it on its thread belong to it. An async span takes its opener's trace and lends it to polls.
- Each lane carries the relations `trace.span` and `trace.parent` (the remote parent, 0 for none) as eventfull relation values. At most `TRACES_NESTED_MAX` (16) nested traces per thread; a span past it is counted in `Counts::untraced`.
- The hot path keeps its cost. `Open` stays 184 B (const assert in `crates/logweaver_marks/src/mark.rs`). A span with no trace records through the same code as before (`record_with`'s const generics).
- Where: `SpanTrace`, `SpanIds` and the `traceparent` text in `crates/logweaver_core/src/trace.rs`; the trace stack and context in `crates/logweaver_marks/src/trace.rs`; the record part in `src/record.rs`; the relations in `crates/logweaver/src/tracks.rs` and `src/writer.rs`.
- Tested: `crates/logweaver_marks/tests/it/trace.rs` (nesting, async spans, polls, the limit), `crates/logweaver/tests/it/trace.rs` (the trace, relations and key a run holds).

### ✅ CORE-4 levels-and-targets
- Levels, targets and the filter that selects them at run time, the same for the macros and the `tracing` layer.
- A filter is directives in `RUST_LOG`'s form (`eventfull_store=debug,ww_tape::read=trace`): a default level and a level per target. The longest target that covers a callsite's target decides. An application reads it from `LOGWEAVER_LOG` at start (`Filter::from_env`) and replaces it at run time (`set_filter`). Span and regular-expression filters are refused.
- Each callsite caches whether the filter selects it, decided at its first mark: a mark that is off stays one load and one branch. Replacing the filter recomputes the cache of every callsite seen, then runs the hooks of bridges. `logweaver_tracing`'s rebuilds `tracing`'s interest cache; `logweaver_log`'s sets `log`'s maximum level.
- Where: `Level` in `crates/logweaver_core/src/level.rs`, saved in 3 bits; `Filter` in `crates/logweaver_marks/src/filter.rs`, `set_filter` and the hooks in `src/selection.rs`, the cache in `src/callsite.rs`.
- Tested: `crates/logweaver_marks/src/filter.rs` (directives), `tests/it/filter.rs` and `crates/logweaver_tracing/tests/it/filter.rs` (targets, replaces, a replace while threads mark); a mark off in BENCH-1.

## CAP: capture in the application

### ✅ CAP-1 logging-macros
- `error!` to `trace!`, `span!` and `event!` with named fields, on the marks crate's callsite statics (CAP-9). A field's kind is declared (`bytes: u64 = n`) or left to its value (`ArgKind::Any`); a value that does not fit is a compile error. Values are encoded, never formatted, and evaluated only while the mark is recorded.
- Where: proc macros in `crates/logweaver_macros`; `macro_rules!` wrappers in `crates/logweaver_marks/src/macros.rs`; `FieldValue` in `src/mark.rs`, which types fit which kind in `src/fit.rs`; `span_with` in `src/mark.rs`.
- Tested: `crates/logweaver_marks/tests/it/macros.rs`; refused calls in `crates/logweaver_compile_fail/tests/cases`; `span!` off and on in BENCH-1.

### ✅ CAP-2 thread-buffers
- Records go into a buffer of the calling thread: no shared lock on the hot path. The drain swaps a thread's buffer for a spare every 10 ms, so a warm drain allocates nothing. A full buffer drops records and counts them.
- Where: `crates/logweaver_marks/src/thread.rs` (buffers, their size a setting: `set_thread_buffer`), `src/drain.rs` (`Drain`, `Draining`), `src/counts.rs` (`counts`).
- Tested: `crates/logweaver_marks/tests/it/drain.rs`, `tests/it/warm.rs`; `src/drain.rs` unit tests place each drop with its buffer; `cargo bench -p logweaver_benchmarks --bench marks` (BENCH-1).

### 💡 CAP-3 tsc-clock
- Times are read from the CPU's time-stamp counter where it is invariant. A clock map, kept up to date off the hot path, maps them to the monotonic clock. Elsewhere the monotonic clock is read directly.
- Deferred: the host monotonic clock in ns comes first. A TSC read costs about 7 ns against 23 ns, which matters only once a real trace shows it.

### ✅ CAP-4 in-process-writer
- `logweaver::Writer`, a `logweaver_marks::Sink`, writes the drained buffers into a run of an eventfull store, in memory or in a project file. `Draining` runs it, or a `Drain` of the application's own.
- The run's shape, which eventfull's trace panel reads:
  - one events track per thread and depth, with `Ends::Spans` and the dimensions `depth` and `thread`, a `MarkItem` per record;
  - series tracks with a `group` dimension (CAP-10);
  - callsite definitions as typed items (`CallsiteDef`), each put once, on the keyed state track `logweaver.callsites` (key: the callsite's number), which each piece of the run carries (CAP-22);
  - what was lost as `Loss` items on the track `logweaver.losses`: per thread, the marks' totals and the writer's own;
  - each replace of the filter as a `FilterChange` on the track `logweaver.filters` (CAP-15), and the filter in force on the state track `logweaver.filter_in_force`;
  - the boosts in force on the keyed state track `logweaver.boosts_in_force` (CAP-17);
  - async spans on lanes of their own (`thread` is `async`), and those open on the keyed state track `logweaver.open_spans` (CAP-25);
  - a map track from the host clock to UTC (key 0x5554), its segment read at the writer's start (CAP-22);
  - times in ns of the host's monotonic clock (key 0x4057), which lines up with live data on the host clock with no map;
  - the marks' clock and its map to the host clock, read once at the start with an error bound;
  - the API bundle of `logweaver_core`, so a reader decodes the run without logweaver's crates (`run_options`).
- Once the drain took the last records of an ended thread (`Sink::ended`), a thread that started later takes its lanes. That is one of the same name, or any thread for lanes named `shared`. Marks of two threads never overlap on a lane.
- Threads without a name use `shared` lanes; threads of new names do too, once the run holds half of `lanes_max`.
- `Writer::in_store` writes into a new run of an open store (`StoreRun`), which others read while it is written: a timeline over the marks of its own process. It writes as `Writer::new` does and cuts nothing, as the store's other runs share its pieces. Dropped, it closes its run; an error of that is kept for `take_drop_failure`.
- In memory the store's bound drops the oldest pieces, and a reader's `dropped` counts the records gone. The totals of what was lost are written again in each new piece, so they outlive the piece that first held them.
- Limits are settings: `depth_max` and `lanes_max`, which bounds the threads that mark at once; a record past them is counted lost. `seal_every` says how often chunks are sealed.
- A crash of the process loses the records not drained, and those drained but neither sealed nor in the live log. A crash of the machine also loses what the system had not written.
- Where: `crates/logweaver/src` (`writer.rs`, `place.rs` for the runs it writes into, `lanes.rs` for the threads' lanes, `tracks.rs` for the track definitions, `clock.rs` for the clocks and the map).
- Tested: `crates/logweaver/tests/it/contract.rs` on a run in memory; `tests/it/crash.rs` kills a writing process with SIGKILL; `tests/it/losses.rs`; its cost limits in BENCH-1. `tests/it/lanes.rs` keeps the newest of 100 000 threads in one run. `tests/it/store.rs` reads a live run from its store, past its bound too.

### 📋 CAP-5 ring-writer
- The buffers go into a collector's ring (RING-1) instead: a crash loses nothing that was written.

### 📋 CAP-6 metrics-tracks
- Series tracks of the process's own metrics: CPU time, resident memory, allocator counters, queue depths, frame times.

### ✅ CAP-7 redaction
- A field declares who may see its values, `Privacy`: plain, private or secret. Its callsite's definition in the run carries the mark (wire w1.6). Without a mark a number or bool is plain, text and bytes are private.
- The macros take the mark after the kind: `label: str private = path`. A secret value is evaluated and never copied into the mark, by `end_span!` and `Marker::field` too. A raw identifier declares its name without `r#`.
- The writer leaves the argument of a secret field out of every record and of the listed open spans, whoever set it. A callsite without a secret field costs its writer one check a record, the thread that logs nothing.
- `PrivacyRules` (`Setup::privacy`, `Writer::privacy`) marks unmarked fields by exact name, for `tracing` and `log`. A callsite's mark wins, except over a rule `secret`, which no later rule replaces either. The definitions carry the outcome. `Logging::unmatched_rules` and `Writer::unmatched_rules` name the rules that found no field.
- The echo writes a private value, and unmarked text or bytes, as its `Shape`: `<text, 48 bytes>`; a secret as `<secret>`. The formatted messages of `tracing` and `log` are unmarked text. `Echo::show_unmarked` shows unmarked values.
- `logweaver_redact` holds the policies of a reader or an export: keep, shape, hash under a key made per export, drop. The timeline shows a secret field as `<secret>`.
- Not covered: a secret formatted into a message, unless a rule hides `message`.
- A secret set by a field's index stays in the process's memory, and so in a core dump, until the buffer is reused. `Debug` of marks and buffers prints lengths, no values.
- Where: `crates/logweaver_core/src/privacy.rs`; `crates/logweaver_redact`; `crates/logweaver/src/privacy.rs`; `crates/logweaver_macros/src/input.rs`; `crates/logweaver_decoder/src/decoder.rs`.
- Tested by searching the files and the echo for the secret: `crates/logweaver/tests/it/privacy.rs`, `crash.rs` (after SIGKILL), `tests/it/privacy.rs` of both bridges.
- Tested: `crates/logweaver_marks/tests/it/privacy.rs` (the marks and their `Debug`), `crates/logweaver_redact/tests/it/policies.rs`.

### ✅ CAP-8 tracing-subscriber
- `logweaver_tracing`: a `tracing` subscriber on the marks crate. Each callsite becomes one marks callsite, its fields arguments of any kind. Each enter to exit of a span is a span mark, each event an instant. An event with text has the message `{message}`, so a reader shows the text and not the event's file and line.
- Off, it answers `Interest::never`, and a level hint of off while the filter selects nothing (CORE-4). Each `set_filter` rebuilds the interest cache. On, a span's state sits in atomics in its thread's slab. Making, entering, leaving, cloning and closing it take no lock, on any thread. A span past its thread's slab is kept under a lock instead.
- A parent that encloses a span on its thread shows in its depth; any other parent is its cause. Long text is cut at `TEXT_MAX`, a warn or error event's at `ARGS_WIDE_MAX`, and counted.
- Where: `crates/logweaver_tracing` (`subscriber.rs` over `recorder.rs`, `values.rs` for the fields, `slots.rs` for span state, `ids.rs` and `spans.rs` for spans past a slab).
- Tested: `crates/logweaver_tracing/tests/it/spans.rs`, `tests/it/events.rs`, `tests/it/threads.rs`, `tests/it/warm.rs`; its cost limits in BENCH-1.

### ✅ CAP-9 marks-crate
- `logweaver_marks`: callsite statics registered at their first mark, span guards, instants and buffers per thread (CAP-2). Also gauges, `cause` links across threads, a `suppress` guard and a host monotonic clock in ns. Std only: never ww_tape or eventfull.
- In a browser page (`wasm32-unknown-unknown`) the marks read the page's clock, as std has none there; `just check` builds it.
- Where: `crates/logweaver_marks` (`mark.rs`, `callsite.rs`, `record.rs` for the record layout, `args.rs` for the arguments' encoding).
- Tested: `crates/logweaver_marks/tests/it/marks.rs`, `tests/it/drain.rs`, `tests/it/warm.rs`; its cost limits in BENCH-1.

### ✅ CAP-10 system-sampler
- The writer samples the process's CPU, RSS, disk, GPU and network into series tracks with a `group` dimension.
- An application turns it on with `Writer::sample`, given a `Probe`; `SystemProbe` reads Linux's `/proc/self` and the first DRM card's `gpu_busy_percent`.
- A series per quantity, of `u64` on the host clock: `cpu_percent`, `resident_bytes`, `gpu_busy_percent`, and bytes a second read and written to disk and received and sent on the network.
- The groups are `cpu`, `memory`, `disk`, `gpu` and `network`. A value the probe does not know is flagged `sample::UNKNOWN`, such as a rate at the first sample.
- `sample_every` is a setting (100 ms). The sampler runs at the end of a drain; a drain later than a period starts a new grid.
- Where: `crates/logweaver/src/sample` (`mod.rs` for the series, `system.rs` for the probe), `tracks.rs` for the track definitions.
- Tested: the parsers and the grid in unit tests; `crates/logweaver/tests/it/sample.rs` reads the series of a written run.

### 📋 CAP-11 trace-ring
- The writer's run is held in memory up to a limit, a setting; the oldest pieces are dropped. 64 MiB holds about 4.5 M records.
- As a flight recorder, the ring records at a more verbose filter than the file, such as debug. A save keeps the window around an error (CAP-12).
- Its limits are CAP-22's `Keep`: bytes, and age once eventfull's memory bound takes a time. The writer's `Cutting` cuts and trims it as it does a project of files (`crates/logweaver/src/cutting.rs`).

### 📋 CAP-12 trace-save
- A trace held in memory is saved into a project file on request.

### ✅ CAP-13 span-decoder
- `logweaver_decoder` names the marks of a run in eventfull's timeline. A decoder made per run (eventfull TL-90) reads the definitions in force on the run's keyed `logweaver.callsites` track once and names each `MarkItem` from them. Runs of other processes give one number to other callsites; each is named from its own. An application registers it in one call (`register`). With `register_with_own_run`, the run the process writes is named from its live callsites, also those not sealed yet.
- A run whose first pieces are gone names its marks from the pieces left (CAP-22).
- Async spans (`AsyncMarkItem`) are named as marks are; their tooltip adds the opening thread and how they ended (CAP-25).
- Labels, longest first: the message with its arguments filled in (`logweaver_core::pieces`) and the fields it does not place, the message alone, the callsite's name. The tooltip lists each field by name, the level, the place, the cause; the colour category is the level. A warm frame allocates nothing.
- Where: `crates/logweaver_decoder/src` (`lib.rs` the factory, `table.rs` the run's and the live tables, `decoder.rs`); `crates/logweaver_core/src/message.rs`.
- Tested: `crates/logweaver_decoder/tests/it/two_runs.rs`: two writer processes give callsite 1 to other callsites, each run is named from its own, a warm frame counts no allocation. `tests/it/own.rs`; the unit tests of `decoder.rs` and `message.rs`.

### ✅ CAP-14 tracing-layer-form
- `logweaver_tracing::layer()`: CAP-8's subscriber as a `tracing_subscriber` layer over a Registry. It stacks with the fmt layer, so an application keeps its console output and records into a run.
- Span ids are the Registry's. The layer finds a span's state by that id in a table of its own (CAP-19). The state sits in the subscriber's slabs; open marks stay on the thread's stack.
- Two forms (CAP-19). `layer()` makes the marks' filter the stack's global filter, so fmt prints what the run records. `layer_own_filter()` puts the layer behind its own filter (`MarksFilter`), so fmt prints what its own filter selects. Byte budgets and boosts apply as in the subscriber.
- Where: `crates/logweaver_tracing` (`layer.rs`, `tracked.rs` for its table; `recorder.rs` shared with the subscriber); `examples/fmt_and_file.rs` writes fmt and a project file.
- Tested: `crates/logweaver_tracing/tests/it/layer.rs` (fmt and each form in one stack, filter replaces, boosts, budget, parents across threads, allocations); `--bench tracing_layer` (BENCH-1).

### 🚧 CAP-15 remote-filter
- The filter (CORE-4) is replaced while the process runs, without a rebuild or a restart, by three routes:
  - a call in the process (`set_filter`), for an application with its own settings;
  - an optional WireWeaver resource of the application, for tools and agents: `filter` and `set_filter` calls on wire line w0;
  - the collector, which hands a new filter to the processes it serves through the ring's control area (RING-1).
- Every change of the filter is a record of the run, so a reader sees which records were selected when. Each replace is kept as a `FilterChange` (number, time, filter, origin), and the drain hands it to its sink before its records (`Sink::filter`).
- Where: `FilterChange` in `crates/logweaver_marks/src/filter.rs`; `set_filter_from` and the last `FILTER_CHANGES_MAX` changes in `src/selection.rs`, handed on in `src/drain.rs`. The API in `crates/logweaver_remote_api`, served by `FilterServer` in `crates/logweaver_remote`.
- Tested: `crates/logweaver_marks/tests/it/filter.rs` (each change once, a new drain, a gap past the max); `crates/logweaver_remote/tests/it/served.rs` (a client reads and replaces, refusals); the API snapshot in `crates/logweaver_remote_api/tests/it/evolution.rs`.
- The writer saves each change as a `logweaver_core::FilterChange` on the track `logweaver.filters`, at the time it was put in force. A run's first change is the filter in force at the writer's first drain. The same change is put on the state track `logweaver.filter_in_force`, which each piece of the run carries.
- Where of the record: `FilterChange` in `crates/logweaver_core/src/item.rs`, written in `crates/logweaver/src/writer.rs`; tested in `crates/logweaver/tests/it/filters.rs`.
- Open: the collector's route (RING-1).

### ✅ CAP-16 target-budgets
- A byte budget per target per second, a setting (`set_target_budget`, default `TARGET_BUDGET_DEFAULT`, 16 MiB; `None` turns it off). Past it, the target's records are dropped and counted: one verbose target cannot flood the run.
- Each target gets a slot at its first callsite; the first `TARGETS_MAX` targets have a budget each, the rest share one, named `*`. A thread takes grants of a target's budget under its own buffer's lock, so a record under budget costs a compare and a subtract.
- The drain hands each target's drops since the drain before to its sink (`Sink::over_budget`). The writer saves them as `Loss::Target` (wire w1.1) on the track `logweaver.losses`, like a full thread buffer's `Loss::Thread`.
- Where: `crates/logweaver_marks/src/budget.rs`, spent in `src/thread.rs`, handed in `src/drain.rs`; `Loss::Target` in `crates/logweaver_core/src/item.rs`, written in `crates/logweaver/src/writer.rs`.
- Tested: `crates/logweaver_marks/tests/it/budget.rs` and the unit tests of `budget.rs`: a flood loses past the budget, other targets and threads stay whole. `crates/logweaver/tests/it/losses.rs` finds the drops in the run.

### ✅ CAP-17 level-boosts
- A raise of the filter that ends by itself: for a target and a time, such as `ww_tape::read=trace` for 30 s. Or inside each span of one name and its children, on the thread that opened it; the span itself is recorded.
- The filter in force before comes back when the boost ends, also over a replace made meanwhile. At most `BOOSTS_MAX` (16) at once, each for at most `BOOST_LASTING_MAX` (1 h).
- Routes, as CAP-15's: a call in the process (`boost`, `boost_from`, `end_boost`); the WireWeaver resource (`boost`, `end_boost` and `boosts` calls, recorded as `FilterOrigin::Remote`). The collector's route comes with CAP-15's (RING-1).
- A drain ends the boosts due at its start. A span boost keeps its slot in each callsite's masks: a mark off and in no boost's raise stays one load and one branch.
- Each start and end is a record of the run: kept as a `BoostChange`, handed to the sink (`Sink::boost`), saved as `logweaver_core::BoostChange` (wire w1.1) on the track `logweaver.boosts`. The boosts in force at the writer's first drain come first.
- Each start is also put on the keyed state track `logweaver.boosts_in_force`, and deleted at its end. Each piece of the run carries the boosts in force (CAP-22).
- Where: `crates/logweaver_marks/src/boost.rs`, `boost` and the masks in `src/selection.rs`, `src/callsite.rs`, `src/thread.rs`; `write_boost` in `crates/logweaver/src/writer.rs`; the calls in `crates/logweaver_remote_api` and `crates/logweaver_remote`.
- Tested: `crates/logweaver_marks/tests/it/boost.rs` (ends driven by `end_boosts_due` at chosen times, spans on their thread only, nesting, a gap past the max); `crates/logweaver/tests/it/boosts.rs`; `crates/logweaver_remote/tests/it/served.rs`; `crates/logweaver_core/tests/it/wire.rs`.

### 📋 CAP-18 tracing-span-boosts
- A boost inside spans does not reach `tracing`'s spans and events through the bridge: the subscriber asks `selects`, which knows only the boosts everywhere. A boost everywhere reaches them (the replace hook rebuilds `tracing`'s interest cache).
- Where: `crates/logweaver_tracing/src/subscriber.rs`.

### ✅ CAP-19 tracing-layer-cost
- The layer keeps each span's state id in a table of its own, by the Registry's span id. It needs no span lookup, lock or box. A warm span allocates nothing. The table's place drops the id's generation, so a thread's spans reuse one cache line.
- `layer()` is the stack's global filter: it answers `register_callsite`, `enabled` and `max_level_hint` from the marks' filter (CORE-4), with its boosts. A span or event the filter leaves out reaches no layer, so fmt prints only what the run records.
- `layer_own_filter()` is the opt-in form: the same layer behind `MarksFilter`, a per-layer filter, so fmt keeps its own filter. `tracing`'s per-layer filter costs each span about 40 ns more; this form has no cost limit.
- In both forms, each filter replace (CAP-15) and each start and end of a boost (CAP-17) rebuilds `tracing`'s interest cache and level hint.
- The table reads a span's home entry before it walks its probes: a lookup takes 1.0 ns instead of 2.4 ns.
- `tracing`'s floor, raw on 1 thread: a Registry and a no-op layer take 47 to 49 ns. With a per-layer filter: 95 ns. With a global filter instead: 48 to 49 ns. The subscriber's own work is 41 to 49 ns net.
- The layer costs the global floor, the subscriber's work, and a few ns for its table.
- A/B on m1-omarchy, pinned to cores 2-5, 6 runs each. Before the home lookup: 91.2 to 91.4 ns net on 1 thread. After: 86.0 ns.
- On m1-omarchy, 9 runs of `--bench tracing_layer`, each beside `--bench tracing_floor`. They ran pinned to cores 2-9 (two clusters), at a load average of 4 to 6:

  | | Before the home lookup | After |
  |---|---|---|
  | `layer()` on 1 thread, net | 93.5 to 100.7 ns, missed once | 89.5 to 98.2 ns, kept in all 9 |
  | `layer()` on 4 threads, net | 105 to 205 ns, missed twice | 103 to 147 ns, kept in all 9 |
  | `layer()` off | 1.11 to 1.71 ns | 1.10 to 2.22 ns, missed once |
  | Floors on 4 threads, raw: per-layer, global | up to 196 ns, 81 ns | 97 to 208 ns, 48 to 162 ns |
  | `layer_own_filter()` on 1 thread, net | 138 to 143 ns | 132 to 141 ns |

  - In the runs before, both span misses came with risen floors on 4 threads.
  - After, the off miss (2.22 ns, run 2) came with floors on 1 thread at their usual 47.6 and 95.5 ns.
  - A warm frame allocates nothing. Before, 0.5.0: 244 ns net on 1 thread, one allocation a span. 0.6.0: 134 to 144 ns, the per-layer form only.
- The one miss of a span off (2.22 ns) and the spread across two clusters are BENCH-4's.
- Where: `crates/logweaver_tracing/src/layer.rs`, `src/tracked.rs`; the floor in `crates/logweaver_benchmarks/benches/tracing_floor`.
- Tested: `crates/logweaver_tracing/tests/it/layer.rs` (fmt and each form, the layer above and under fmt, a filter replace and a boost reaching fmt); `--bench tracing_layer` and `--bench tracing_floor`.

### ✅ CAP-20 log-facade
- `logweaver_log`: a `log::Log` that records the `log` calls of libraries as marks; `init()` installs it. The marks macros stay the fast path for the application's own code.
- Each `log` site (target, file, line, level, and the message when static) becomes a marks callsite at its first record. A static message is the callsite's message and name; a formatted one goes into a `message` field, cut as `Marker::text` says and counted.
- Key-values (log's `kv`) are the callsite's fields, named by their keys: numbers, booleans and text as they are, other values formatted. A key the callsite lacks is counted lost.
- The filter, the budgets and the boosts apply as to the marks. `log`'s maximum level follows `max_level_boosted` through a replace hook, so a call finer than every selected level is `log`'s own check.
- A warm call finds its callsite in a cache of its thread by the addresses of its file, target and static message, and allocates nothing. A record made by hand, its file not static, looks in a shared table under a lock.
- Beside `tracing`: one `log` logger per process, so `log` records go through `logweaver_log` or through `tracing_log::LogTracer` into `logweaver_tracing`, never both. `tracing`'s `log-always` would record each event twice; the crate docs and README say so.
- Where: `crates/logweaver_log` (`lib.rs` the logger, `callsites.rs`, `values.rs`); `max_level_boosted` in `crates/logweaver_marks/src/selection.rs`; `Text` in `crates/logweaver_marks/src/text.rs`, shared with `logweaver_tracing`.
- Tested: `crates/logweaver_log/tests/it/run.rs` (a dependency's `log::info!` in a run read back), `records.rs`, `filter.rs` (filter, boost, budget, maximum level), `tracing_route.rs`, `warm.rs`; `--bench log` (BENCH-1).

### ✅ CAP-21 one-call-setup
- An application starts logging in one call and ends it with a guard:
  - `logweaver::start!(path)` creates a project file, begins a run, puts the filter in force and starts the drain thread. It returns a `Logging` guard. `setup!(path)` gives the `Setup` builder first: filter, drain period, writer settings, probe, project and run options.
  - The producer comes from the calling crate (`producer!`): its binary's name, else its package's, and the package's version. A git SHA is optional.
  - The filter is `LOGWEAVER_LOG`'s unless given (`filter`, `default_filter`). One guard at a time: a second start is refused.
  - `Logging::finish` stops the drain after a last drain, then finishes and closes the run. It returns the first error: the drain's panic, a failed write, the last seal, the close. A drop does the same and keeps the error (`drop_failures`, `take_drop_failure`).
  - The bridges install beside it: `logweaver_tracing::layer()` in the application's own stack, `logweaver_log::init()`. The setup does not install them: `logweaver` sits under the bridges, and an application with a stack adds the layer to it. An `EnvFilter` and `layer()` are two global filters: fmt prints and the run records what both select.
- Where: `crates/logweaver/src/setup` (`mod.rs` the builder and macros, `logging.rs` the guard, `producer.rs`, `error.rs`); `Filter::from_env_or` in `crates/logweaver_marks/src/filter.rs`.
- Tested: `crates/logweaver/tests/it/setup.rs` (finish, drop, a refused start, a failed write, `LOGWEAVER_LOG` in a child process); `crates/logweaver_tracing/tests/it/setup.rs` (`EnvFilter`, fmt and each layer form); `crates/logweaver_log/tests/it/setup.rs`. The example `crates/logweaver_tracing/examples/fmt_and_file.rs` and the README's getting started use it.

### ✅ CAP-22 cut-and-keep
- An application's runs go into its one project, a folder of piece files, a piece per local day by default; each piece decodes alone. Cut by calendar period (hour, day, week, month; local, UTC or fixed zone), bytes or age; any trigger cuts.
- Pieces are trimmed by a keep time, total bytes or count, oldest first. `Setup::cut`, `keep`, `cut_rule` and `keep_rule` set the policies; the defaults are a local day, 64 MiB and keep everything.
- `Setup::start` opens the project when it exists, else creates it, and begins a new run: starts in one day write their runs into one piece. A run a killed process left open is recovered at the next start.
- Instances: without an instance id a start takes the first project no other process holds (`app`, `app_1`, `app_2`, ...); with `Setup::instance(id)` its own (`app-id`), numbered on a clash. `instances_max` (16) bounds the projects held by others that a start tries; `Logging::path()` names the one taken. The run record's application item is a `logweaver_core::Instance`: the id and the projects passed over.
- The writer cuts at the first drain where the rule is due. It seals its lanes, cuts with the period's label (`00000003-2026-12-13.wwt`) and writes a map segment to UTC. It trims after each cut and on `Logging::trim()`. A failed delete takes the piece off the project all the same (eventfull's `Trimmed::left`). It is counted (`Logging::trim_failures`, the first error kept), the project writes on, and the next trim deletes the file.
- Decisions take time as a `Now` from a `NowSource` (`Setup::now`): wall time, host clock and zone. `Cut` cuts when `now` lies in a later period than the piece's first record, so a clock set back never cuts twice for one label. `Keep` never takes the piece being written. The calendar is `jiff`.
- The project's entries are dated by that `Now` too, so a piece's start is its cut's time. Every cut is the writer's: the store's own cut by size is off.
- Built for pieces that decode alone: callsites on a keyed state track, the filter and boosts in force on state tracks.
- Where: `crates/logweaver/src/files` (`cut.rs`, `keep.rs`, `period.rs`), `cutting.rs` (`Cutting`, `Trimmer`), `writer.rs` (`cut_due`), `setup/mod.rs` and `setup/instance.rs`; `crates/logweaver_core/src/instance.rs`.
- Tested: `crates/logweaver/tests/it/files.rs`: days in UTC and CET with 23 and 25 hours, a clock set back, week 53, keep by age, bytes and count.
- Tested: `tests/it/cut.rs`: ten simulated days keep seven day pieces by count, and by a keep time of seven days over the cuts' dates. One cut per day; a failed delete counted, writes going on, the file deleted at the next trim.
- Tested: `tests/it/project.rs`: two starts, a held project, named instances, a second process, kill -9 and a restart. And `tests/it/pieces.rs`.

### ✅ CAP-25 async-span
- `async_span!` opens a span that crosses `.await` and threads: a `Send` guard, or `in_future` around a future. `end_span!` ends it with fields declared as `_` at the start. Dropped without an end, it is recorded as dropped; off, it costs a check.
- The writer puts each on the first async lane free at its start, and lists the open ones at each seal. `finish` records those still open as open; keys left on the track name what a killed process waited for.
- Where: `crates/logweaver_marks/src/async_span.rs`, `open.rs`; `crates/logweaver/src/async_spans.rs`; `crates/logweaver_core/src/async_span.rs` (w1.3); `docs/spans.md`.
- Tested: `tests/it/async_spans.rs` of `logweaver` and `logweaver_decoder`, `async_span.rs` of `logweaver_marks`; `logweaver/tests/it/crash.rs` (SIGKILL). BENCH-1 on gpd-omarchy, loaded: off 0.37 ns; on 77 to 88 ns, 4 threads 111 to 135 ns. Unloaded on its Zen5c cores, net of the clock: 91 ns, 4 threads 80 ns.

### ✅ CAP-27 thread-span-end-fields
- A thread span declares fields with the value `_` (`span!("chunk", decode_ns: u64 = _)`) and sets them at its end with `end_span!`, or while open with `Marker::field`. The record is written at the end, so a span ends with the sums of its parts.
- `end_span!` takes either guard through the sealed trait `EndSpan`. A borrowed guard, an instant or a value of another kind is a compile error. So is a thread span ended on another thread.
- Where: `Marker::field` and `EndSpan` in `crates/logweaver_marks/src/mark.rs`; `crates/logweaver_macros/src/input.rs`, `expand.rs`; `docs/spans.md`.
- Tested: `tests/it/span_end.rs` of `logweaver_marks` and `logweaver` (read back from a run); refused calls in `crates/logweaver_compile_fail/tests/cases`. BENCH-1 on alma-1b, load 7 on 14 cores: `span!` ended with a field, net, 81 ns on 1 thread and 95 ns on 4.

### ✅ CAP-28 echo-to-stdout
- `Setup::echo` writes the records at a level and above as text lines to stdout, for journald. A line holds the level, target, message with its fields, then the other fields. A syslog priority prefix and spans are options.
- Bounded: the drain thread queues lines into `Echo::queue_max` bytes and a thread of the echo's own writes them. A line past the queue, refused by the output or still queued at the end is lost. The run counts it as `Loss::Echo` (wire w1.4).
- Where: `crates/logweaver/src/echo.rs`; `Writer::echo`; `Loss::Echo` in `crates/logweaver_core/src/item.rs`; the README section on journald.
- Tested: `crates/logweaver/tests/it/echo.rs` with the held, refusing and open outputs of `logweaver_testkit::out`.

### ✅ CAP-29 long-arguments
- A warn or error mark, other than an async span, holds up to `ARGS_WIDE_MAX` bytes of arguments (CAP-30). Past `ARGS_MAX` (128) they move to a heap buffer of a table of 256, under a lock, on that cold path only. The guard keeps the buffer's slot in place of the arguments, so it does not grow, and gives the slot back as the mark ends. With every buffer taken, a mark keeps 128 bytes. Info and below keep their 128 bytes in place.
- At every level, text or bytes past the room left are cut to fit, never dropped whole. Cut text ends with an ellipsis. The mark's `args_lost` flag is set and `Counts::args_lost` counts it. Another argument past the room is still left out.
- Where: `ArgBuf` in `crates/logweaver_marks/src/args.rs`; `Open::new` in `mark.rs` picks the room by level; the crate's README.
- Tested: `args::tests` of `logweaver_marks`; `tests/it/marks.rs` (`text_that_does_not_fit_is_cut_and_counted`, `a_warning_keeps_text_past_the_room_of_other_marks`, `warnings_one_after_another_each_keep_their_long_text`). The marks bench: `info!` and `span!` on no slower than before.

### ✅ CAP-30 whole-error-causes
- A warn or error mark, other than an async span, holds up to `ARGS_WIDE_MAX` (8 KiB) of arguments; CAP-29 had 255 bytes. Text past 255 bytes is saved as the value kind `LongStr`, with a 2-byte length, and reads back as text. A record of long arguments has one more length byte, flagged in its header.
- `Marker::text` formats a value: on the stack up to `TEXT_MAX`, on the heap past it for those marks. The `tracing` and `log` bridges use it for messages, `Debug` and `Display` values.
- `Causes` writes an error with every `source()` behind it. The `tracing` bridge records `&dyn Error` values that way.
- Info and below are as they were: 128 bytes in place, text cut at `TEXT_MAX`.
- Where: `crates/logweaver_core/src/args.rs`; `args.rs`, `record.rs`, `text.rs` and `mark.rs` of `logweaver_marks`; `values.rs` of `logweaver_tracing` and `logweaver_log`.
- Tested: `long_text_reads_back_as_text` (core), `text::tests`, `an_error_is_kept_with_its_causes` (tracing), `a_long_error_message_is_whole` (log), `a_long_cause_is_whole_in_the_run_and_the_echo` (writer).

### ✅ CAP-31 standard-places
- `Setup::unit("backupd")` writes the program's log into its standard folder, so a reader finds it by the unit's name. A system unit has `/var/log/logweaver/UNIT` from `LOGS_DIRECTORY`. Another program has `logweaver/UNIT` in the user's state folder.
- It keeps 30 days and at most 512 MiB unless told otherwise.
- A user unit with `LogsDirectory=` has `log/logweaver/UNIT` in the state folder; readers look there too.
- Where: `crates/logweaver/src/places.rs`; `Setup::unit` and `make_folder` in `setup/mod.rs`.
- Tested: `places::tests`, `crates/logweaver/tests/it/places.rs`.

- A program that runs for one line: CAP-36.

### ✅ CAP-32 echo-repeats
- `Echo::repeats` writes the first lines of a callsite in each period, then one line with the count of the rest. The run keeps every record.
- Where: `crates/logweaver/src/repeats.rs`; `count_line` in `echo.rs`.
- Tested: `repeats::tests`, `echo::tests`, `crates/logweaver/tests/it/repeats.rs`.

### ✅ CAP-34 privacy-by-target
- `PrivacyRules::field_in(TARGET, NAME, PRIVACY)` marks a field in the callsites of a target and the modules below it. A program shows its own fixed messages and hides those of its dependencies.
- The longest target wins, then the rule for all. A secret that holds is never opened. `unmatched_rules` names one as `NAME in TARGET`.
- Where: `crates/logweaver/src/privacy.rs`.
- Tested: `privacy::tests`; `a_rule_of_one_target_shows_its_messages_and_hides_those_of_others` in `crates/logweaver_tracing/tests/it/privacy.rs`.

### ✅ CAP-35 long-events
- `MarksLayer::long_events(LEVEL)` gives `tracing` events at a level and above the room of a warning, `ARGS_WIDE_MAX`. The default is warn. `InstantMark::long_args` does it for one mark.
- An event past 128 bytes takes the lock and the heap of CAP-29; one within them costs nothing more. The macros' path is as it was.
- Limit: a span's values keep 128 bytes in its mark.
- Where: `crates/logweaver_marks/src/mark.rs`; `layer.rs` and `recorder.rs` of `logweaver_tracing`.
- Tested: `an_info_event_keeps_every_field_when_the_layer_is_told_to` in `crates/logweaver_tracing/tests/it/layer.rs`.

### ✅ CAP-36 short-runs
- A unit's project takes `UNIT_RUNS_MAX` (16) runs; the next start begins `log+1` beside it. `+N` follows a full project, `_N` belongs to a process that ran at the same time. `Setup::runs_max` changes it or turns it off.
- A start counts the runs under the project's lock, so starts at once never overfill one. A project damaged at its end by a power failure is left readable, and the next is begun.
- A start reads no old piece and trims only when it began a project. The keep rule counts all projects of the unit by the names, sizes and times of their files, and removes whole ones. None is opened; one that a process holds stays.
- A unit's run ends without waiting for the disk (`Setup::outlasts`). A record at the error level waits at the next seal.
- Built on eventfull's CORE-218 to CORE-220 and ww_tape's FMT-29.
- Where: `crates/logweaver/src/setup/rolls.rs`, `others.rs`, `cutting.rs` (`trim_once`), `writer.rs` (`sync_errors`).
- Tested: `crates/logweaver/tests/it/rolls.rs`, with processes at once, a lost page and the bytes of a run after 100 others. Cost: BENCH-5.

### ✅ CAP-37 passed-over-projects
- A start leaves a project it cannot open for what it holds, and takes the next. So it does with one that a build with another file format began. An error of the system stays an error.
- The format is what the first piece states: the wires of `eventfull_core` and `ww_tape`. It is read before the project is opened, from the piece's head and at most 64 KiB after it. A format change that bumps neither wire is not seen.
- `Logging::passed_over` gives each project with its reason; the log begins with a record `log.passed_over` for each. `StartError::NoneOpened` after 64.
- Builds of two formats that take turns in a unit each go on in their own newest project.
- A trim reads another project of the unit before it removes it. One it cannot read stays and is told: `TrimError::Unread`.
- Where: `crates/logweaver/src/setup/passed.rs`, `rolls.rs`, `others.rs` (`remove`).
- Tested: `crates/logweaver/tests/it/project.rs` and `rolls.rs`, with a project written by eventfull 0.130 (`tests/it/data`).

### ✅ CAP-39 spans-known-at-their-end
- `since` takes the start of a stretch in which the thread is blocked. `Since::end` records it once, as a span, when it is over; `Since::end_past` only when it lasted long enough. Dropped, it records nothing. A wait for a lock is the case it is for.
- The start is read by the call itself, on the marks' clock, after the thread is registered. The guard stays on its thread.
- A stretch in which its thread made a mark or ended a span would overlap that span. It is refused and counted in `Counts::overlapped`, by the thread's mark number and depth at both ends, so other marks cost nothing more.
- Where: `crates/logweaver_marks/src/since.rs`; `docs/spans.md`.
- Tested: `crates/logweaver_marks/tests/it/since.rs`. BENCH-1 on a server CPU (EPYC Genoa), loaded: off 0.4 to 0.5 ns. On, net of the clock: 29 ns, 4 threads 32 to 33 ns.

### ✅ CAP-40 android
- The capture crates build for Android and read the system there as on Linux. The host clock is named by the boot's id, which an ordinary app may read; where it may not, the key is the fixed one.
- Android keeps its time zones in one file. The crate reads it, so a day is cut at the phone's midnight, not at UTC's.
- An app has no `HOME` and no state folder of its own: it gives `Env::state_home` its private folder.
- Where: `crates/logweaver/src/clock.rs`, `crates/logweaver/Cargo.toml`.
- Tested: built for `aarch64-linux-android`; not run on a device.

### ✅ CAP-41 run-before
- `Logging::run_before` tells how the newest run before this one ended: `Closed` by its logging, or `Cut` by a kill, a crash or a power failure. None for the first.
- It holds over the change to the unit's next project. Runs of other instances are not looked at.
- Where: `crates/logweaver/src/setup/rolls.rs`, `logging.rs`.
- Tested: `a_restart_after_a_kill_the_same_day_recovers_the_project`, `a_start_tells_how_the_run_before_ended_across_projects`.

### ✅ CAP-42 text-rules
- `PrivacyRules::texts` gives every text of a record to a function of the application before the run and the echo take it. It is for what libraries format into their messages, such as an address with its key.
- It is a net below marks and rules by name. It sees fields marked plain too, not bytes, field names or fixed source texts.
- A text made longer than an argument holds is left out, and the record says so.
- Where: `crates/logweaver/src/privacy.rs`, `echo.rs`.
- Tested: `a_rule_for_texts_rewrites_them_in_the_files_and_the_echo_whatever_the_fields_name`, a search of the files' bytes.

### ✅ CAP-43 long-log-records
- `MarksLogger::long_records(LEVEL)` gives `log` records at a level and above the room of a warning, `ARGS_WIDE_MAX`, as CAP-35 does for `tracing` events. The default is warn.
- `MarksLogger::new` makes a logger that an application's own hands its records to, beside a console.
- Where: `crates/logweaver_log/src/lib.rs`.
- Tested: `a_long_info_message_is_whole_when_the_logger_is_told_to`.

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
- The collector cuts and trims each application's run by CAP-22's policies. A piece per period, a day by default; the oldest pieces trimmed by a keep time.
- The policies, the cuts and the trims are built in the writer (CAP-22: `Cutting`, `crates/logweaver/src/cutting.rs`); the collector passes them to its writer.

## QRY: queries

### ✅ QRY-1 span-queries
- Spans over a duration by call site; time spent per call site and per thread. A trace read across runs: its tree with self and total time per span, its critical path, its time summed per callsite and field.
- `Trace::read` takes a trace id and `Runs`; nodes join as nested, continued or caused. `align::Clocks` puts every host's marks on the first root's clock: peer maps first, UTC elsewhere, with error bounds. Fields are inherited from the nodes above. `Trace::sums` takes a `Policy`, which decides what its keys show of private values. Limits `TRACE_NODES_MAX`, `CAUSED_MAX`.
- `overview::Profile` gives per callsite the marks, summed span time and longest span, and per thread the marks and the time in outermost spans. `overview::Over` gives the spans of at least a length, longest first, at most `SPANS_OVER_MAX`, and counts all. Both group by callsite name across runs.
- Where: `crates/logweaver_query/src/trace/`, `crates/logweaver_query/src/overview/`, `crates/logweaver_query/src/align.rs`, `crates/logweaver_query/src/sites.rs`; docs in `docs/spans.md`, `docs/queries.md`.
- Tested: `trace::tests`, `align::tests`, `crates/logweaver_query/tests/it/trace.rs` (a job across two processes and a worker thread: tree, times, critical path, sums, hidden values in keys), `crates/logweaver_query/tests/it/overview.rs` (a child's run: profile, long spans).
- Open: marks nested in an async span's polls join a trace only through `caused_by`. Async spans have no per-thread time.

### ✅ QRY-2 error-overview
- Errors and warnings grouped by call site and by kind, with counts and first and last times.
- `overview::Problem::read` groups `Level::Error` and `Level::Warn` marks by level and callsite name. Each group has its count and the first's message with its arguments, as the caller's `Policy` shows them. First and last starts are on the clock the caller names (`UTC_CLOCK` dates them), with error bounds. Errors come first, then the most frequent.
- Where: `crates/logweaver_query/src/overview/problems.rs`; docs in `docs/queries.md`.
- Tested: `crates/logweaver_query/tests/it/overview.rs` (two errors of one callsite and a warning, dated in UTC).

### ✅ QRY-3 run-diff
- What differs between two runs: call sites seen in one only, counts, durations.
- `Profile::diff` pairs two profiles by callsite name: each side's `SiteTime` or `None`; callsites seen in one only first, then by change of total time.
- Where: `crates/logweaver_query/src/overview/diff.rs`; docs in `docs/queries.md`.
- Tested: `crates/logweaver_query/tests/it/overview.rs` (a run before and after: an instant renamed, one step more; both runs read together add up).

### ✅ QRY-4 agent-tools
- The `logweaver` command: `why`, `lines`, `errors`, `trace`, `runs`, `changes`, `history`, `quiet`, `slow` and `lanes`, as text or JSON lines. It reads this PC's logs. Private values show as their shape without `--private`.
- On a terminal a slow question counts its seconds; an answer with a hidden cause says that `--private` shows it.
- Not planned now: an MCP server. Agents use the command.
- Where: `crates/logweaver_cli` (`waiting.rs` counts the seconds), `crates/logweaver_cli_args`, `crates/logweaver_words` (questions from arguments, answers as text or JSON lines).
- Tested: `crates/logweaver_cli/tests/it/start.rs`, `ask.rs`, `crates/logweaver_query/tests/it/slow.rs`, unit tests.

### 💡 QRY-5 text-search
- Search over dynamic strings (error messages, paths): an index or a summary per chunk.

### ✅ QRY-6 chrome-trace-export
- A trace's spans, instants and cause links as Chrome trace event JSON, which Perfetto and `chrome://tracing` open.
- `chrome::write` writes one process per run, one thread per lane (a pseudo-thread per async span lane, past `ASYNC_TID_BASE`). A span is a complete event, an instant a point event; a node continued or caused from elsewhere gets a flow event pair. The pair links it to its parent. A `Policy` decides which values it shows. Bounded by `cap`, a `Count<Item, u32>` argument (`EVENTS_MAX` the suggested default).
- Where: `crates/logweaver_query/src/chrome.rs`.
- Tested: `chrome::tests` (escaping, microsecond formatting, pseudo-thread ids), `crates/logweaver_query/tests/it/chrome.rs` (the trace of QRY-1's fixture, parsed back: nesting, flow pairs, the cap, a root's remote parent).

### ✅ QRY-7 find-runs
- The logs under the standard places with a run that touches a window, those being written included. Only the pieces the window touches open. A folder that cannot be read is part of the answer. A root that holds piece files itself is read as one program's log, as a copied folder is.
- A source opens each run and piece once and keeps it for its next question; files are read side by side. A question about a month of ten programs takes about 2 s.
- Where: `crates/logweaver_query/src/find.rs`, `opens.rs`.
- Tested: `crates/logweaver_query/tests/it/find.rs`, `opens::tests`.

### ✅ QRY-8 lines
- The records of a window as lines in time order over many programs. They filter by unit, level, target, field, text and trace. Repeats fold into one line with a count. A message that is only a field names no kind: such lines fold by their callsite's name.
- Limits: items given, records read, bytes of a text. What a limit cuts, the answer names.
- Where: `crates/logweaver_query/src/runs.rs`, `filter.rs`, `fold.rs`.
- Tested: `crates/logweaver_query/tests/it/lines.rs`, unit tests of `filter.rs`, `fold.rs` and `sites.rs`.

### ✅ QRY-9 why
- The failures of a window by kind. Each has its cause as the logs name it, and the lines of its trace in every program. Shared field values such as a request id join lines too.
- A cause that no line names reads "not logged". A link by time alone is never a cause.
- Where: `crates/logweaver_query/src/why.rs`.
- Tested: `crates/logweaver_query/tests/it/why.rs`, `faults.rs` (whole faults over several programs), `why::tests`.

### ✅ QRY-10 run-ends
- How each run ended: finished, killed or still running. Its last lines, what its threads logged and what was lost.
- Where: `crates/logweaver_query/src/ends.rs`.
- Tested: `crates/logweaver_query/tests/it/ends.rs`.

### ✅ QRY-11 travelling-answers
- A question and its answer are saved types of wire line w1, so a relay carries them between PCs. The side that answers decides what the asker may see.
- `merge` puts the answers of several PCs together and names those that were silent.
- `rounds::follow_ups` gives the questions of a second round: the lines of each failure's trace, turn or session on every PC. `merge` takes both rounds and links those lines to the failure.
- Where: `crates/logweaver_answer`; `crates/logweaver_query/src/merge.rs`, `rounds.rs`.
- Tested: `crates/logweaver_answer/tests/it` (round trips, evolution), `crates/logweaver_query/tests/it/merge.rs`, `rounds.rs`.

### ✅ QRY-12 journal-source
- The systemd journal as a second source of lines, read in place through `journalctl`. Its texts carry no marks, so they count as private; so do unit descriptions and the command name a process gives itself. `Journalctl` reads all of it, the system's part or the user's own.
- Where: `crates/logweaver_query/src/journal.rs`.
- Tested: `crates/logweaver_query/tests/it/journal.rs`, unit tests.

### ✅ QRY-13 changes-and-spread
- What changed before a failure, from records of target `changed` and unit starts and stops. What else failed near its time in other programs.
- Where: `crates/logweaver_query/src/changes.rs`, `beside.rs`.
- Tested: `crates/logweaver_query/tests/it/why.rs`, `changes::tests`.

### ✅ QRY-14 history-and-silence
- Since when a kind of failure occurs and how often, steadily or in bursts; "at least since" where the files begin. What logged regularly and stopped.
- Where: `crates/logweaver_query/src/history.rs`, `quiet.rs`.
- Tested: `crates/logweaver_query/tests/it/history.rs`, unit tests.

### ✅ QRY-15 slow-requests
- The slowest requests of a window and where their time went, the way between processes apart. A source without spans is not read.
- Where: `crates/logweaver_query/src/slow.rs`.
- Tested: `crates/logweaver_query/tests/it/slow.rs`.

### ✅ QRY-16 run-lanes
- The lanes each run uses against the most its writer allows, each with its thread, depth, marks and first and last mark. A run whose lanes are used up says so: a record that needs one more is lost. The run saves the limit; an older one says it is not known.
- Where: `ends::lanes` in `crates/logweaver_query/src/ends.rs`, `WriterLimits` in `crates/logweaver_core/src/limits.rs`, `crates/logweaver_words/src/text/lanes.rs`; the command `logweaver lanes`.
- Tested: `crates/logweaver_query/tests/it/run_lanes.rs`, `crates/logweaver_words/src/text/tests.rs`, `crates/logweaver_cli/tests/it/ask.rs`.

## PROP: across processes and hosts

### ✅ PROP-1 context-carriers
- Trace context carried in HTTP headers, WireWeaver requests, the `TRACEPARENT` environment variable for child processes, and a field of queue messages.
- `Marker::context` gives the context to hand on; `trace_parent` takes it. HTTP and `TRACEPARENT` carry `TraceParent` text (`TRACEPARENT_HEADER`, `TRACEPARENT_ENV`, `trace::from_env`); a WireWeaver call carries it in `CallContext::trace`; a queue message holds a `TraceContext` field. `logweaver_remote` records each filter change as a span that continues the caller's trace.
- Where: `crates/logweaver_marks/src/trace.rs` (the carriers' table in its docs), `crates/logweaver_remote/src/lib.rs`; docs in `docs/spans.md`.
- Tested: `crates/logweaver/tests/it/carriers.rs` (a child process through `TRACEPARENT`, a filter server in another process through a WireWeaver call over TCP), the queue doctest of `trace`.

### ✅ PROP-2 remote-parents
- Runs of several processes read together: a span joins its remote parent by id; fan-in as links.
- `logweaver_query::join::Runs` gives `span`, `remote_parent` (`Parent::Absent` when the parent's run is missing), `continued_by`, and for fan-in `links` and `enclosing`. A link is a mark nested in the span whose `trace_parent` is another request's context; it adds no saved kind. A mark is looked for on the lanes keyed by its thread (`tracks::lane_key`), then on the others; the lanes of one thread share its name.
- Where: `crates/logweaver_query/src/join.rs`, `crates/logweaver/src/tracks.rs`; docs in `docs/spans.md`.
- Tested: `crates/logweaver_query/tests/it/join.rs` (two child processes' project files: remote parent, continuations, a link and its batch, a parent whose run is missing). `tests/it/lanes.rs`: threads on one set of lanes.

### ✅ PROP-3 clock-alignment
- A request and its response give an offset between two hosts' clocks with an error bound; the pairs make a clock map between the runs.
- The host clock's key is per host and boot (`host_clock_key`: the Linux boot id folded; `HOST_CLOCK` where none is read). `peers::round_trip` hands the writer a `RoundTrip` (`host_tick` on this side, the peer's key and readings from its reply). The writer keeps a map track to each peer: segments between consecutive trips' middles, bound by the larger half round trip less the peer's time. Limits `ROUND_TRIPS_MAX`, `PEERS_MAX`; lost trips are `Loss::RoundTrips` (w1.5).
- Where: `crates/logweaver/src/peers.rs`, `crates/logweaver/src/clock.rs`; docs in `docs/spans.md`.
- Tested: `peers::tests` (two simulated hosts, a drifting peer within the bound); `crates/logweaver/tests/it/peers.rs` (the map read back and checked against the simulated peer, a lost trip counted).
- Open: off Linux the boot is not named yet and runs keep `HOST_CLOCK`.

### ✅ PROP-6 tracing-traces
- `logweaver_tracing` keeps each span's trace from its creation. A span's field `traceparent` continues the context it names and is not saved as a value. A child belongs to its parent's trace on whatever thread it is entered. A mark nested in its trace on its thread records nothing more.
- `MarksLayer::traced` and `MarksSubscriber::traced` start a trace at every root span, or continue the one of `TRACEPARENT`. The later marks of a span entered many times name its first as their parent.
- Where: `crates/logweaver_tracing/src/traces.rs`, `recorder.rs`; docs in the crate's *Traces* section.
- Tested: `crates/logweaver_tracing/tests/it/traces.rs`; the cost of a span in BENCH-1. `--bench tracing_layer` ran beside 0.10.1 on one PC with 9 of 24 cores busy: 4 runs each on 4 fast cores, spans without a trace. Net medians: 121 ns on 1 thread (0.10.1: 117 ns), 163 ns on 4 threads (180 ns). Both versions miss the limits there. Runs differ by 10 ns.

### 📋 PROP-5 span-id-index
- Lookups by span id through ww_tape's postings index of relation values, not chunk scans: lifts the cap of `RELATION_SCAN_CHUNKS_MAX` chunks a lane.
- Open: ww_tape reserves `RelationIndex::Postings` but does not build it yet.

## BENCH: benchmarks

### ✅ BENCH-1 call-latency
- Latency of one log call on the calling thread at p50 to p99.9, with one and four threads. The message is the one Quill's logger benchmarks use. Verdicts that fail a run, on the median:
  - a mark off: 2 ns;
  - a span on: 100 ns on 1 thread, 150 ns on 4 at once, net of the two clock reads a span takes (BENCH-2);
  - a record into the run: 200 ns and 16 bytes;
  - `log::info!` on through `logweaver_log`: 150 ns on 1 thread and 200 ns on 4 with key-values, 250 and 300 ns with a formatted message, as `tracing`'s formatted `info!`;
  - a frame's marks: under 1% of the frame;
  - a warm frame: no extra allocation.
- Where: `crates/logweaver_benchmarks/benches`.
  - `marks` (`cargo bench -p logweaver_benchmarks --bench marks`): a mark off, a span on 1 and 4 threads, `span!` with a field off and on, and records lost.
  - `marks` also: `async_span!` with a field set at its end, off and on 1 and 4 threads (CAP-25).
  - `marks` also: `span!` with a field set at its end by `end_span!`, off and on 1 and 4 threads (CAP-27).
  - `marks` also: `since` ended with a field, off and on 1 and 4 threads (CAP-39).
  - `marks` also: Quill's message through `info!` (a string, an integer, a double), off and on 1 and 4 threads; a frame's share of 1/60 s.
  - `marks` also: a warm frame's allocations, and a record into the run with the bytes it holds.
  - `tracing` (`--bench tracing`): an `info_span!` through `logweaver_tracing`, off and on 1 and 4 threads.
  - `tracing` also: a frame's share, records lost and a warm frame's allocations.
  - `tracing_layer` (`--bench tracing_layer`): the same through `logweaver_tracing`'s `layer()` on a Registry (CAP-14), under the same limits.
  - `log` (`--bench log`): Quill's message through `info!`, `tracing`'s `info!` on the subscriber, and `log::info!` formatted and with key-values (CAP-20). All four run in one process, so a loaded machine slows each alike.
  - `tracing_floor` (`--bench tracing_floor`): an `info_span!` in `tracing` stacks that record nothing, beside the subscriber and both forms of the layer; no limits (CAP-19).
- Tested on an M1 Max (Linux):
  - marks: a mark off and `span!` off take 0.33 ns. A span on takes 68 ns on 1 thread and 73 ns on 4; `span!` with a field on takes 81 ns. A warm frame allocates nothing.
  - `logweaver_tracing`: `info_span!` off takes 1.12 ns. On, it takes 99 ns on 1 thread and 99 to 101 ns on 4; a clock read there is 19.5 ns.
  - `logweaver_tracing`'s `layer()`, pinned to the performance cores, 9 runs: `info_span!` off takes 1.10 to 2.22 ns, missed once. On, 89.5 to 98.2 ns net on 1 thread and 103 to 147 ns on 4. A warm frame allocates nothing (CAP-19).
  - with the filter (CORE-4), on the performance cores: a mark off takes 0.33 ns, `info_span!` on 98 to 99 ns.
  - the writer: a record of spans 3 deep into a run in memory takes 68 ns on the drain's thread. It holds 7.2 bytes, sealed.
  - `info!` with Quill's message: off 0.33 ns; on 56 ns on 1 thread and 56 ns on 4 (p99.9 up to 259 ns).
  - `log` bench on m1-omarchy, 3 other sessions building: off, `log::info!` takes 0.33 ns, as `tracing::info!`; `info!` 1.32 ns.
  - on, 1 and 4 threads: `info!` 57 ns, `tracing::info!` formatted 153 to 165 ns, `log::info!` formatted 146 ns, `log::info!` key-values 94 to 97 ns. Warm frames of `log` calls allocate nothing.
  - `log` alone, with a logger that does nothing, takes 7 ns a call and 16 ns with a visit of three key-values.
  - a frame (a span and 10 instants), marks on: 484 ns, 0.0029% of a 60 Hz frame; through `logweaver_tracing` 720 ns, 0.0043%.
- The frame is 1/60 s: its work is not timed, as marks of microseconds vanish in the noise of a real frame's work.

### ✅ BENCH-2 tracing-span-margin
- The span limits of BENCH-1 are net of the clock. The bench reads `logweaver_marks::now` on the PC and subtracts two median reads from each span-on median. It prints the raw median, the clock read and the net median; the verdict is on the net.
- Applies to `span`, `span!` and `info_span!` on 1 and 4 threads. `info!` takes one read and keeps its raw verdict.
- Where: `report::spans_net` and `latency::clock_read` in `crates/logweaver_benchmarks`, used by both benches.
- Tested on m1-omarchy, 10 runs of each bench: every span verdict kept. The clock read is 28.4 to 29.4 ns.
  - `info_span!` on 1 thread: raw 95.8 to 105.7 ns, net 38.7 to 48.8 ns.
  - `info_span!` on 4 threads: raw 97.3 to 104.5 ns, net 40.3 to 46.7 ns.
  - `span` raw 63 to 115 ns (one outlier), net 6.1 to 56.8 ns; `span!` net 11.7 to 23.4 ns.

### ✅ BENCH-3 frame-records-lost
- A bench's records are each handed on by the drain thread or dropped and counted on a full buffer. The verdict "records lost" keeps a drop only on a full buffer, so a drain late on a loaded host does not fail the run.
- Cause of the loss of 41051 records on m1-omarchy: under load, the drain thread woke late from its 1 ms sleep. It was away longer than the 31 ms frames take to fill a 16 MiB buffer.
- Before measuring, a buffer is filled with no drain: the records a full one holds, and how long the calls take to fill it. A drop is on a full buffer when the drain took at least that many records from the dropping thread.
- The report line shows records lost of records made, the drops, how long the drain was away at most and how fast a buffer fills. A frame counts its 11 records; before, `made` counted frames.
- Where: `crates/logweaver_benchmarks/src/tally.rs` (`Drains`, `Buffer`), `workload::fill`, `report::records_lost`.
- Tested: `crates/logweaver_benchmarks/tests/it/records.rs`.
  - On m1-omarchy under a 4-job build: in 80 runs the drain was away 20.7 ms at most, and nothing dropped.
  - With 4 MiB buffers and the drain pinned to the build's CPU, frames dropped 1389 and 3143 records. Each drop was on a full buffer and counted (away 8.3 ms, fill 8.7 ms).

### 🐛 BENCH-4 off-on-efficiency-cores
- `info_span! off` misses its 2 ns limit on a loaded host. Under a 4-job build, 23 of 80 runs of the `tracing` bench gave 2.9 to 3.0 ns.
- Pinned to an M1 Max efficiency core (Icestorm, 2.06 GHz), it takes 2.9 to 3.0 ns. On a performance core it takes 1.12 ns. The scheduler puts the measuring thread on an efficiency core when the performance cores are busy.
- Pinned to the performance cores, `layer()`'s `info_span!` off missed once in 9 runs, at 2.22 ns, with the floors at their usual values (CAP-19). The off path is `tracing`'s level check alone.
- On two clusters, a run's time varies by about 10 ns with where its threads run. Pinned to one cluster it varies by 0.3 ns.
- Where: the `off` measurements of `crates/logweaver_benchmarks/benches`; the `marks` bench's 2 ns limit likely too.

### 🚧 BENCH-5 one-line-run
- `--bench start`: a program that runs for one line in its standard place, after 10, 500 and 5,000 runs. It measures whole projects, so the start that makes one counts. Goal: under 10 ms and 10 KB a run, the same at each count.
- On a laptop's btrfs disk at load 9: p50 5.5 ms after 10 runs and 7.3 ms after 5,000. p99 is 18 to 24 ms. A run adds 30.7 KB at each count.
- Before CAP-36 it grew: 127 to 146 ms and 272 KB a run after 50 runs.
- By the runs a project takes, at load 18: 8 gives a p50 of 6.7 ms and 41 KB. 16 gives 9.1 to 9.4 ms and 31 KB. 24 gives 13 to 18 ms and 28 KB. 64 gives 22 ms and 25 KB. On a quieter PC, 32 gives 8.5 ms.
- Left: a run adds 20.5 KB, of which 9 KB index, 4.7 KB close and 6.7 KB records. A new project adds 147 KB more, its types' schemas. The bench's limit is 32 KiB until these shrink.
- Where: `crates/logweaver_benchmarks/benches/start/main.rs`.

### 🐛 BENCH-7 ended-span-off
- `span!` ended by `end_span!` misses the 2 ns limit of a mark that is off. On a server CPU (EPYC Genoa) it takes 7.5 to 8.5 ns, and the other forms take 0.2 to 0.9 ns.
- `end_span!` takes the guard by value. The likely cause is the copy of the guard; not confirmed. A span whose field is set through its guard and that ends by its drop is not affected.
- Where: `span! ended with a field, off` of `crates/logweaver_benchmarks/benches/marks`; `end_span!` in `crates/logweaver_macros/src/expand.rs`.

## BUILD: build and tooling

### ✅ BUILD-1 workspace
- The workspace, its crate map and layers, spirit_level at the big tier with the ai add-on, the just recipes and CI.
- Where: `Cargo.toml`, `spirit_level.toml`, `justfile`, `.github/workflows/ci.yml`.

### ✅ BUILD-2 cross-repo-patch
- logweaver and eventfull depend on each other by git, crate by crate. logweaver's workspace patches `logweaver_marks` to its own path, and applications name both repos by the same URL form. Otherwise cargo builds two copies, and marks land in a buffer nobody drains.
- Where: `[patch."https://github.com/romixlab/logweaver"]` in `Cargo.toml`; the URL form for applications in `AGENTS.md`, Layout.

### 📋 BUILD-3 marks-surface
- `logweaver_marks` offers 64 public items per 1000 code lines, past spirit_level's 50; an exception holds it there until 2027-06-30. Move what only the macros' expansion names behind one hidden module, or out of the crate.
- Where: `[[exceptions]]` of `pub-surface` in `spirit_level.toml`.

### ✅ BUILD-4 installed-set
- `just install` installs the `logweaver` command as a binkeep set in the user's scope, which keeps earlier releases for a rollback. A PC without binkeep gets it by `cargo install`.
- Where: `deploy/binkeep.toml`, `install` in `justfile`.

## Dropped and superseded

- CAP-24 failed-delete-stops-writes: fixed before a release by eventfull 0.96.0 and ww_tape 0.29.0; folded into CAP-22.
