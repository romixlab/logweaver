# Changelog

All notable changes to logweaver are recorded here, newest first. The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/).

[FEATURES.md](FEATURES.md) holds the current status of every feature; this file only records what changed. IDs in parentheses (`CAP-1`, `COL-1`) refer to FEATURES.md. All crates share one version (`[workspace.package]`).

## [Unreleased]

### Added

- `Writer::in_store` writes into a run of an open store, which others read while it is written (CAP-4).
- `since`, `Since`: a wait recorded once as a span, at its end, only when it was long (CAP-39).
- `Counts::overlapped` counts such waits refused because their thread made a mark meanwhile (CAP-39).
- On Android the host clock is named by the boot and days are cut in the phone's time zone (CAP-40).
- `Logging::run_before`: whether the run before was closed or cut short (CAP-41).
- `PrivacyRules::texts` rewrites every text of a record before the run and the echo take it (CAP-42).
- `MarksLogger::long_records` keeps long `log` messages whole from a chosen level up (CAP-43).

### Fixed

- A start knows a project of another file format also behind a long first head, as trims leave it (CAP-37).
- A trace in memory keeps its totals of lost records when the pieces that first held them are dropped (CAP-4).

### Changed

- **Breaking:** `MarksLogger` is made by `MarksLogger::new()`, no longer a unit value (CAP-43).
- **Breaking:** takes exact_units 0.3.1, wire_weaver 0.27.0 and ww_tape 0.35, as its users must (BUILD-2).
- Files are of ww_tape 0.35; runs written by logweaver 0.12 open as before (CAP-36).

## [0.12.2] - 2026-12-25

### Fixed

- A restart goes on in its own log when eventfull states an older format than its newest (CAP-37).

## [0.12.1] - 2026-12-24

### Changed

- A filter holds up to 256 directives and 12 KiB of text, instead of 64 and 4 KiB (CORE-4).

### Fixed

- A mark in a browser page reads the page's clock instead of panicking (CAP-9).

## [0.12.0] - 2026-12-24

### Added

- `logweaver lanes` lists each run's lanes against the most it may have, with thread, first and last mark (QRY-16).
- `--root` also reads a folder that holds the piece files of one program, copied from another PC (QRY-7).
- A run saves its writer's `lanes_max`: `WriterLimits`, track `logweaver.limits`; wire revision w1.7 (QRY-16).
- `Wanted::Lanes` and `RunInfo::lanes`; wire revision w1.1 of `logweaver_answer` (QRY-16).
- `Logging::passed_over`: the projects a start left, each with its reason; the log begins with a record of each (CAP-37).
- `Setup::runs_max`, `Setup::outlasts`, `Writer::sync_errors` and `places::is_project`, for programs that run for one line (CAP-36).
- The bench `start` measures a program that runs for one line: its time and the bytes it adds (BENCH-5).

### Changed

- **Breaking:** `Trace::sums` takes a `Policy`, which hides private values in the keys of its groups (QRY-1).
- `just install` installs the `logweaver` command as a binkeep set where binkeep is, with a rollback (BUILD-4).
- **Breaking:** files are of ww_tape 0.33 and eventfull 0.131; logweaver 0.11 cannot read them (CAP-36).
- `Setup::unit` begins the next project, `log+1`, after 16 runs; its keep rule counts all of them (CAP-36).
- A unit's run ends without waiting for the disk, unless it logged an error (CAP-36).
- A start no longer trims, except as it begins a unit's next project (CAP-22, CAP-36).
- **Breaking:** `StartError::NoneOpened` and `TrimError::Unread` are new; `take_trim_failure` returns a `TrimError` (CAP-37).
- A start leaves a project begun by a build with another file format, and logs into the next one (CAP-37).

### Fixed

- JSON answers escape U+200E, U+200F, U+061C, U+2028 and U+2029 of the logs (QRY-4).
- A start whose project cannot be read logs into the next one instead of keeping no log (CAP-37).
- A trim leaves a unit's old project it cannot read, and says which (CAP-37).
- A run of one line costs the same after thousands of runs: about 7 ms and 31 KB (CAP-36).
- A unit's project damaged by a power failure no longer refuses the next start (CAP-36).

## [0.11.0] - 2026-12-23

### Added
- `tracing` spans continue the trace of a `traceparent` field, and `traced()` starts one at each root span (PROP-6).
- `logweaver_words`: the command's questions from arguments and answers as text or JSON lines, as a library (QRY-4).
- `Journalctl::System` and `Journalctl::User` read one part of the journal, so two readers give no entry twice (QRY-12).
- `rounds::follow_ups` asks other PCs for a failure's trace, turn and session; `merge` links their lines to it (QRY-11).
- `PrivacyRules::field_in` marks a field in the callsites of one target alone (CAP-34).
- `MarksLayer::long_events` lets `tracing` events of a chosen level keep up to 8 KiB of fields (CAP-35).

### Changed
- Built on eventfull 0.129: the command and the readers open runs written by programs on it (QRY-7).
- **Breaking:** `Journalctl` is an enum; `Journalctl::All` is the former `Journalctl` (QRY-12).

## [0.10.1] - 2026-12-23

### Fixed
- Lines of `tracing` events show their text as the message, not the event's file and line (CAP-8, QRY-8).

## [0.10.0] - 2026-12-23

### Added
- `Setup::unit` logs into a program's standard folder and keeps 30 days or 512 MiB (CAP-31).
- `Echo::repeats` writes a callsite's first lines in each period, then a count of the rest (CAP-32).
- `logweaver_answer`: questions about logs and their answers as saved types on wire line w1 (QRY-11).
- The `logweaver` command says why something failed and lists lines, errors, runs, changes and slow requests (QRY-4, QRY-15).
- The command counts the seconds of a slow question on a terminal and says when a cause is private (QRY-4).
- Find the runs a window touches, tell how each ended, merge several PCs' answers (QRY-7, QRY-10, QRY-11).
- Read several programs' runs as lines in time order, filtered, repeats folded, private values hidden (QRY-8).
- Failures of a window with their cause, linked lines, changes before them and what else failed (QRY-9, QRY-13).
- The systemd journal as a source of log queries; histories of failures and lines gone silent (QRY-12, QRY-14).
- `span!` takes fields `= _`, set at the end by `end_span!` or while open by `Marker::field` (CAP-27).
- `EndSpan`: `end_span!` ends a thread span as well as an async span (CAP-27).
- `Setup::echo`, `Echo`: records at a level and above as text lines to stdout, for journald (CAP-28).
- `Loss::Echo` counts the echo's lost lines in the run; wire revision w1.4 (CAP-28).
- `ARGS_WIDE_MAX`: warn and error marks hold up to 8 KiB of arguments (CAP-29, CAP-30).
- `Privacy`, `Shape`, `Field::with_privacy`: a field's definition says who may see its values; wire revision w1.6 (CAP-7).
- The macros take `plain`, `private` or `secret` after a field's kind: `token: str secret = t` (CAP-7).
- `PrivacyRules`, `Setup::privacy`, `Writer::privacy`: fields of `tracing` and `log` marked by name (CAP-7).
- `Logging::unmatched_rules`, `Writer::unmatched_rules`: the privacy rules that matched no field yet (CAP-7).
- `Privacy::is_secret`: whether a field's values are never written (CAP-7).
- `logweaver_redact`: `Policy` keeps, shapes, hashes or drops values for a reader or an export (CAP-7).
- `Echo::show_unmarked` writes the values of unmarked fields as they are (CAP-7).
- `Marker::text`, `Causes`: a value formatted as text; an error with every cause behind it (CAP-30).
- Saved data: value kind `LongStr`, text with a 2-byte length; older readers refuse it (CAP-30).
- `SpanTrace`, `SpanIds`, `TraceParent`, `parse_traceparent`: W3C trace context of spans and its text form (CORE-3, PROP-1).
- `MarkItem::trace` and `Record::trace` name a span's trace; wire revision w1.5 (CORE-3).
- `Marker::trace_parent`, `new_trace`, `context`: a span continues or starts a trace and hands on its context (CORE-3).
- `AsyncSpan::trace_parent`, `new_trace`, `context`; an async span takes its opener's trace and lends it to polls (CORE-3).
- `trace` module: span ids, the calling thread's trace (`current`) and `TRACEPARENT` (`from_env`) (CORE-3, PROP-1).
- `Counts::untraced` counts spans past `TRACES_NESTED_MAX` nested traces that record no trace (CORE-3).
- Lanes carry each mark's span id and remote parent as relations `trace.span` and `trace.parent` (CORE-3).
- State track `logweaver.span_ids` holds the key that turns a run's span ids back into mark ids (CORE-3).
- The writer saves the trace a span names; `OpenSpan::trace` lists an open async span's (CORE-3).
- `logweaver_remote` records filter changes as spans that continue the caller's `CallContext::trace` (PROP-1).
- The `trace` docs list the carriers: HTTP header, WireWeaver call, `TRACEPARENT`, a queue message's field (PROP-1).
- `logweaver_query::join::Runs`: runs of several processes read together; spans found by id, remote parents, continuations (PROP-2).
- `Runs::links`, `Runs::enclosing`: fan-in through nested marks that continue other requests' traces (PROP-2).
- `tracks::lane_key` gives the key of a thread's lane at a depth (PROP-2).
- `peers::round_trip`, `RoundTrip`: the writer maps this host's clock to a peer's, bound by half the round trip (PROP-3).
- `host_tick` reads the host clock; `Loss::RoundTrips` counts trips not written; wire revision w1.5 (PROP-3).
- `logweaver_query::trace::Trace`: a trace across runs as a tree with total and self time per span (QRY-1).
- `Trace::critical_path` and `Trace::sums`: what a trace's end waited on, its time per callsite and field (QRY-1).
- `logweaver_query::align::Clocks`: runs of several hosts on one clock, through peer maps or UTC, with error bounds (QRY-1).
- `Value` of `logweaver_core` prints as text: numbers, text as it is, bytes in hex (QRY-1).
- `overview::Profile`: marks and span time per callsite and per thread of runs read together (QRY-1).
- `overview::Over`: the spans that took at least a given time, longest first, at most `SPANS_OVER_MAX` (QRY-1).
- `overview::Problem`: errors and warnings grouped by callsite, with counts, first and last times and a message (QRY-2).
- `Profile::diff`: per callsite, time and counts before and after, callsites seen in one run first (QRY-3).
- `logweaver_query::chrome::write`: a trace as Chrome trace event JSON, opened by Perfetto (QRY-6).

### Changed
- An async span's end copies the span once instead of twice, about 4 ns faster (CAP-25).
- Breaking: `chrome::write` and `Problem::read` take a policy and hide private values unless it keeps them (QRY-2, QRY-6, CAP-7).
- The echo writes private values and unmarked text or bytes as their shape, messages of `tracing` and `log` included (CAP-7).
- The value of a field marked `secret` is never written; the echo and the timeline show `<secret>` (CAP-7).
- `end_span!` and `Marker::field` leave out a secret value; `Debug` of marks and arguments prints lengths (CAP-7).
- The macros name a field `r#type` as `type`, as `tracing` does (CAP-7).
- `tracing` and `log` warnings and errors keep texts up to 8 KiB; `tracing` errors keep their causes (CAP-30).
- A second thread of a name in use has lanes named `NAME #2`, no longer its thread number (CAP-4).
- Builds on eventfull 0.103: run records carry `covers_parts` (eventfull CORE-172).
- The host clock's key is per host and boot (`host_clock_key`), no longer the fixed `HOST_CLOCK` on Linux (PROP-3).
- Text or bytes past a mark's argument room are cut to fit and marked, no longer lost whole (CAP-29).
- `WriteError` gains the variant `Echo`: the echo's thread could not be started (CAP-28).
- Updates to eventfull 0.102.0, wire_weaver commit 75ad8803 and exact_units a0ffe7d9; ww_tape stays 0.30.0.

### Fixed
- A program starts about a quarter faster on a long log: its pieces are listed once, not twice (CAP-22).
- `log` calls of a macro that share a line keep each its own message (CAP-20).
- ww_tape 0.30.1: a recording cut off while it had many blocks reads whole.
- Threads that ended give their lanes to later ones: long runs no longer lose the newest records (CAP-4).
- `Runs::span`, `enclosing`, `links`: marks of threads that shared lanes are never taken for each other's (PROP-2).

## [0.9.3] - 2026-12-13

### Changed
- Updates to eventfull 0.99.0, ww_tape 0.30.0 and wire_weaver commit 46d6c93a.

## [0.9.2] - 2026-12-13

### Added
- `async_span!`, `end_span!`, `AsyncSpan`: spans that cross `.await` and threads and end with an outcome (CAP-25).
- Runs gain lanes of async spans and the state track `logweaver.open_spans` of those still open (CAP-25).
- `logweaver_core` w1.3: `AsyncMarkItem`, `OpenSpanItem` and `AsyncEnd`, the saved types of async spans (CAP-25).
- `logweaver_decoder` names async spans, with their opening thread and how they ended (CAP-25).
- Docs page on spans: thread spans, async spans, and how each ends (CAP-25).

### Changed
- Updates to eventfull 0.96.1, on wire_weaver commit 50d98c8a.

### Fixed
- Trims asked for one after another no longer hold up a cut that is due (CAP-22).

## [0.9.1] - 2026-12-13

### Added
- Docs page and example `logs_per_day`: logs cut per day and kept by a keep time (CAP-22).

## [0.9.0] - 2026-12-13

### Added
- `Setup::cut`, `keep`, `cut_rule`, `keep_rule`: the writer cuts pieces by period and trims the oldest (CAP-22).
- `Logging::trim`, `trim_failures`: trims on request; a failed delete is counted and retried, never failing logging (CAP-22).
- `Setup::instance` and `instances_max`: a held project sends a start to the next, numbered `_1`, `_2` (CAP-22).
- `logweaver_core::Instance` on wire line w1.2: the run's instance id and the projects passed over (CAP-22).

### Changed
- Updates to eventfull 0.96.0 and ww_tape 0.29.0: undeletable trimmed files are counted, never stopping writes (CAP-22).
- `Setup::start` opens the app's project, a folder of piece files, and begins a new run in it (CAP-22).
- A second process no longer fails to start: it takes the next free project (CAP-22).

## [0.8.0] - 2026-12-13

### Added

- Each piece of a run carries the callsites, the filter and the boosts in force, so it decodes alone (CAP-22).
- A map track from the host clock to UTC, read at the writer's start, dates a run's records (CAP-22).
- `logweaver_testkit::keyed`: the values in force on a run's keyed state tracks (CAP-22).

### Changed

- `logweaver.callsites` is a keyed state track; `logweaver_decoder` reads this layout only (CAP-13).
- `logweaver_decoder::CALLSITES_READ_MAX` is a `usize`: definitions kept, not read (CAP-13).

## [0.7.2] - 2026-12-12

### Added

- `logweaver::files`: cut and keep policies by calendar period, size, age and count; decisions only (CAP-22).

## [0.7.1] - 2026-12-12

### Added

- README: getting started in an application; the tracing README: `EnvFilter` beside the marks' filter (CAP-21).
- `logweaver::start!` and `setup!`: a run, its filter and its drain in one call, ended by a guard (CAP-21).
- `Writer::take_failure`: the writer's first error, taken out (CAP-21).
- `logweaver_testkit::file`: a run of a project file read back (CAP-21).
- `Filter::from_env_or`: `LOGWEAVER_LOG`'s directives, or a given default when it is not set (CAP-21).

### Changed

- Example `fmt_and_file` starts its run with `logweaver::start!` (CAP-21).

## [0.7.0] - 2026-12-12

### Changed

- Breaking: `logweaver_tracing::layer()` is the stack's global filter; fmt prints only what it records (CAP-19).
- The tracing layer's span: 144 to 90-98 ns net on 1 thread (CAP-19).

### Added

- `logweaver_tracing::layer_own_filter()`: the layer behind its own per-layer filter, the former `layer()` (CAP-19).
- Bench `tracing_floor` shows both layer forms (CAP-19).

### Removed

- Breaking: type `logweaver_tracing::Marks`; `OwnFiltered` names the per-layer form (CAP-19).

## [0.6.0] - 2026-12-12

### Changed

- Breaking: crate `logweaver_view` is renamed `logweaver_decoder` (CAP-13).

### Added

- `logweaver_tracing::layer()`: a `tracing_subscriber` layer that stacks with fmt over a Registry (CAP-14).
- Bench `tracing_layer`: the tracing layer's cost under the subscriber's limits (BENCH-1).
- `logweaver_log`: a `log::Log` that records libraries' `log` calls as marks, key-values as fields (CAP-20).
- `logweaver_marks::max_level_boosted`: the finest level the filter and its boosts select (CAP-20).
- `logweaver_marks::Text` and `TEXT_MAX`: the bounded text formatter, shared by the bridges (CAP-20).
- Bench `log`: `log::info!` next to `info!` and `tracing`'s subscriber in one run (BENCH-1).
- Bench `tracing_floor`: a span's cost in `tracing` stacks that record nothing, beside the subscriber and the layer (CAP-19).

### Changed

- The tracing layer keeps its spans in its own table: 244 to 144 ns a span, no allocation (CAP-19).

## [0.5.0] - 2026-12-11

### Added

- `logweaver_view`: eventfull's timeline names a run's spans, messages and fields from that run's own callsites (CAP-13).
- `logweaver_core::pieces` reads a callsite's message back as text and placeholders (CAP-13).

### Changed

- `logweaver_marks::CallsiteId::new` is public, so a reader looks a callsite up by its number (CAP-13).

## [0.4.1] - 2026-12-11

### Fixed

- A drain reports each thread's drops with the buffer they came from, never a drain early (CAP-2).
- Bench "records lost" keeps drops on full buffers from a late drain, and shows drain and fill times (BENCH-3).
- Bench frames count their 11 records each, not one per frame, in "records lost" (BENCH-3).

## [0.4.0] - 2026-12-11

### Added

- Bench span limits are net of the PC's two clock reads; reports show raw, clock and net (BENCH-2).
- Marks bench: Quill's message through `info!`, and a frame's share of a 60 Hz frame; the tracing bench too (BENCH-1).
- Byte budgets per target: past 16 MiB a second, a target's records are dropped and counted (CAP-16).
- `Loss::Target` in the run: a target's records dropped past its budget, per drain, on wire w1.1 (CAP-16).
- `BoostChange` and `BoostEnd`: a level boost's start and end as saved data, on wire w1.1 (CAP-17).
- Level boosts: raise the filter for a time, everywhere or inside spans of one name, then return (CAP-17).
- The run's `logweaver.boosts` track: each boost's start and end, at the time it took effect (CAP-17).
- Remote filter calls `boost`, `end_boost` and `boosts`: tools raise the filter for a while (CAP-17).

### Changed

- `Loss` borrows the target's name: `Loss<'i>`, with `LossOwned` for readers that keep it (CAP-16).

## [0.3.0] - 2026-12-11

### Added

- `logweaver::Writer`: drained marks into an eventfull run, a lane per thread and depth, with callsites and losses (CAP-4).
- `CallsiteDef`: a call site's definition as saved data, on wire line w1, checked against each release's API snapshot (CORE-1).
- `Record`: a mark as saved data; `Args` splits its tagged arguments without the definition (CORE-2).
- Logging macros `error!` to `trace!`, `span!` and `event!` with typed fields, checked at compile time (CAP-1).
- `FieldValue`: which Rust types fit which kind of field; an application's own types may implement it (CAP-1).
- `span_with`: opens a span and sets its arguments only while it is recorded (CAP-1).
- Compile-fail cases of the logging macros in `logweaver_compile_fail` (CAP-1).
- `span!` off and on in the marks bench (BENCH-1).
- `logweaver_tracing`: a `tracing` subscriber that records spans and events as marks, free while off (CAP-8).
- A bench of `logweaver_tracing`'s cost limits: `info_span!` off, and on 1 and 4 threads (BENCH-1).
- `MarkId::to_bits` and `from_bits`: a mark id packed in one `u64` for an atomic, `None` past its widths (CAP-8).
- `Filter`: marks selected by target and level, as `RUST_LOG` directives, read from `LOGWEAVER_LOG` (CORE-4).
- `set_filter` replaces the filter at run time; each callsite caches its decision, recomputed on a replace (CORE-4).
- `MarkItem` and `Loss`: a record as its track's item and the capture's losses, as saved data (CAP-4).
- `Args::encoded`: a mark's arguments as encoded, which a writer saves as they are (CAP-4).
- `Sink::drained`: a sink is told when a drain ends, so it writes in batches (CAP-4).
- A record into the run in the marks bench: the writer's time and the bytes held a record (BENCH-1).
- `logweaver_testkit::run`: deterministic runs in memory for tests and benches (BENCH-1).
- `Writer::sample`: the process's CPU, memory, disk, GPU and network as grouped series tracks (CAP-10).
- The writer saves each filter change as a `FilterChange` item on the run's `logweaver.filters` track (CAP-15).
- Each filter replace reaches the drain's sink as a `FilterChange` with its time and origin (CAP-15).
- `logweaver_remote_api` and `logweaver_remote`: the filter read and replaced over WireWeaver by tools and agents (CAP-15).

### Changed

- The workspace patches `logweaver_marks`' git source to its path, so eventfull and logweaver share one marks crate (BUILD-2).
- `logweaver_core` moves from wire line w0 to w1.0: runs store its types, so changes follow the w1 rules (CORE-1).
- `Level` is saved data now: shrink_wrap's wire form in 3 bits (CORE-4).
- `logweaver_tracing` follows the marks' filter; a replace rebuilds `tracing`'s interest cache (CAP-8).

### Removed

- `set_level` and `level` of `logweaver_marks` and `logweaver_tracing`: `set_filter` and `max_level` replace them (CORE-4).

## [0.2.0] - 2026-12-11

### Added

- The workspace: eight crates in layers, spirit_level checks, just recipes and CI (BUILD-1).
- `logweaver_marks`: callsite statics, span guards, instants, gauges, cause links and a suppress guard (CAP-9).
- Buffers per thread with a swap-out drain; a full buffer drops records and counts them (CAP-2).
- `Level` in `logweaver_core`, from error to trace (CORE-4).
- A bench of the marks crate's cost limits: mark off, span on 1 and 4 threads, warm frame (BENCH-1).
