# Working on logweaver

Guidance for AI agents and contributors. Read this before changing code.

logweaver records logs, spans and metrics of Rust applications as typed records on exact clocks. They are stored with [ww_tape](https://github.com/vhrdtech/ww_tape) and read on one timeline by people and agents. Its timeline and store come from eventfull. Firmware logs come from other tools (defmt over WireWeaver, logring) and join the same timeline.

## FEATURES.md is the source of truth

[FEATURES.md](FEATURES.md) lists every feature with its status, every known bug, and what is planned, with stable IDs per area (`CORE-1`, `CAP-1`, ...).

- Read the relevant area before starting. A "new" bug or idea is often already recorded.
- Name IDs with a short slug when talking to people (answers, plans, summaries): `CAP-1 logging-macros`, never a bare `CAP-1`. Commit messages, CHANGELOG and code `TODO`s keep the bare ID.
- Update it in the same commit as the code: mark items ✅, 🚧 or 🐛 with a pointer to the code. Add bugs found but not fixed (next free ID of the area). Move obsolete items to *Dropped and superseded*. Never renumber or reuse IDs.
- Track status nowhere else. Code `TODO`s that matter reference an ID: `// TODO(CAP-3): ...`.

## CHANGELOG.md records every change

[CHANGELOG.md](CHANGELOG.md) is the history, FEATURES.md the current state; keep both.

- Every change a user would notice gets an entry under `## [Unreleased]` in the same commit: `### Added`, `### Changed`, `### Fixed`, `### Removed`. One line, at most 20 words, with the feature ID in parentheses.
- Also record breaking API changes and changes of saved data.
- Pure refactors and typo fixes need no entry.
- A version bump moves the `[Unreleased]` entries under `## [x.y.z] - YYYY-MM-DD`.

## Layout

Cargo workspace (`crates/*`), edition 2024, one shared version. The layers and which may depend on which are in `spirit_level.toml` (`[map]`); `spl check` enforces them.

| Layer | Crates | Holds |
|---|---|---|
| contract | `logweaver_core`, `logweaver_answer`, `logweaver_redact`, `logweaver_remote_api` | The saved types: callsite definitions, records, levels, trace ids; questions and answers; the policies that hide private values. No I/O, no_std, builds for wasm32 and bare metal. The remote filter's WireWeaver API, which tools link. |
| ring | `logweaver_ring` | The shared-memory ring between an application and its collector. |
| capture | `logweaver`, `logweaver_marks`, `logweaver_macros`, `logweaver_remote` | What an application links: macros, call sites, buffers per thread, writers; the filter served over WireWeaver. |
| bridges | `logweaver_tracing` | Other logging APIs (`tracing`) recorded as logweaver records. |
| collect | `logweaver_collector` | Rings read, runs sealed, the end of a process recorded, metrics sampled from outside. |
| query | `logweaver_query` | Queries over runs for people and agents. |
| cli | `logweaver_cli`, `logweaver_cli_args`, `logweaver_words` | The `logweaver` command: questions about this PC's logs, answers as text or JSON lines. Its words are a library for tools that relay questions. |
| view | `logweaver_decoder` | Runs in eventfull's timeline: decoders made per run that name its marks. No egui. |
| tests | `logweaver_testkit`, `logweaver_compile_fail` | Test-only: a fixed clock, fake sinks, run builders, compile-fail cases. |
| benches | `logweaver_benchmarks` | Per-call latency, measured as Quill's logger benchmarks do. |

- A binary gets a thin crate of its own when it lands; its clap types go into a `*_args` crate.
- The logging macros are `macro_rules!` wrappers in `logweaver_marks` over the proc macros of `logweaver_macros`; `logweaver_compile_fail` holds the calls they refuse (CAP-1).
- eventfull's crates take `logweaver_marks` by git, and logweaver takes eventfull's. The workspace's `[patch."https://github.com/romixlab/logweaver"]` points that source at `crates/logweaver_marks`, so a build holds one marks crate (BUILD-2).
- An application names logweaver and eventfull by the URLs the two repos use for each other (`https://github.com/...`). Another form, such as ssh, makes cargo build two copies, and the writer drains buffers no mark fills.
- Design notes, open questions and review rounds stay out of this repo. A docs page explains a feature as it is.

## Design rules

- **The hot path never waits and never formats.** A log call encodes its arguments into a buffer of the calling thread. No shared lock, no allocation on a warm path, no `dyn` visitor in the macros' path.
- **Files describe themselves.** A call site's definition is written into the run at its first use. A reader needs no binary, ELF or symbol file.
- **Exact time.** Times are integer ticks of a named clock; maps between clocks carry error bounds (eventfull_time). No float time is stored.
- **Crash safety is stated, not hoped for.** Each writer documents what a crash of the process, of the collector and of the machine loses. A test kills a process to check it.
- **Limits on everything that grows.** Buffers, rings, queues and files have named `_max` limits or settings. A record that does not fit is counted as lost, never silently dropped.

## Commands

```sh
just test        # cargo nextest run, the doctests, and the builds without std (`just check`)
just test --changed  # only the crates changed against main and their dependents
just lint        # fmt --check, typos, clippy -D warnings, rustdoc, spl check; checks only, never edits
just fmt         # cargo fmt and taplo fmt
just release-files    # a release step: saves the API snapshots of its version
just install     # puts the logweaver command on PATH, in the deploy profile
just deploy      # refuses on local changes, git pull --ff-only, build, test
```

`just jobs=N RECIPE` caps build and test parallelism for that run.

Before declaring a change done: `just lint` and `just test` are green.

CI (`.github/workflows/ci.yml`) runs `just lint` and `just test` on every push to `main` and `next` and on pull requests.

## Code conventions

- spirit_level checks the shape of the code at the big tier with the ai add-on (`spirit_level.toml`). Write code that passes from the start; `spl explain LINT` says why a lint exists and how to fix a finding.
- Fix the cause of a finding. A waiver (`// spirit-level: allow(LINT) reason`) only where the code is right as it is.
- No `unwrap`, `expect` or indexing on data from outside (records, files, rings, peers). Errors are `Result`s with typed errors that keep their cause.
- `unsafe` only in crates the map marks `unsafe = true`, each block with a `// SAFETY:` comment.
- Library code never prints. No `todo!`, `unimplemented!` or commented-out code.
- Every public item is documented; the first paragraph is one short sentence.
- Every dependency comes from `[workspace.dependencies]`, with `default-features = false` and only the features in use. No `-sys` crate without a reason here.
- Two native build steps are allowed, and neither compiles C. `cc` is for blake3, under eventfull_store, ww_tape and logweaver_redact. They set blake3's `pure`, so it compiles nothing.
  `wasm-bindgen-shared` comes with eventfull's im_promise and is built for wasm alone. It names a `links` key only to be one version.

## Tests

- Unit tests beside the code; integration tests in each crate's `tests/it/main.rs` with modules.
- Fakes sit behind a `fakes` feature of their crate, turned on by dev-dependencies only. Test-only helpers live in `logweaver_testkit`.
- Deterministic: time is injected, a test waits for a condition and never sleeps.
- A test that kills a process on purpose leaves no core dump (`RLIMIT_CORE` 0 or SIGKILL).
- A bug fix comes with a test that fails without it.

## Saved formats

- The types of `logweaver_core` are saved data: runs store them in files. They are on wire line w1 (`[package.metadata.wire_weaver]`), never on the design line w0, which suits calls only (wire_weaver's `docs/evolution/versions.md`, "Calls and stored values").
- They change only by wire_weaver's evolution rules: fields appended with a default, variants appended, nothing renamed, retyped, reordered or removed. A break moves the crate to the next major line.
- What is added after a released snapshot bumps the wire revision and is marked `#[since = "w1.N"]`.
- `tests/it/evolution.rs` checks the source against the newest snapshot in `api_snapshots/`. A release saves the snapshot of its version with `just release-files`.

## Commits

Conventional Commits with a scope: `feat(capture): ...`, `fix(collector): ...`, `build: ...`. Scopes are the layers (`core`, `ring`, `capture`, `bridges`, `collector`, `query`, `bench`) and `build`, `docs`. Short imperative summary, blank line, body with what and why, and a `Tested:` line. Reference feature IDs: `feat(capture): encode arguments into thread buffers (CAP-2)`.
