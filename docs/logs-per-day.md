# Cut and keep logs by day

An application that logs for months needs its logs split into files it can delete. logweaver writes an application's logs into one project, a folder of piece files, with one piece for each day. The application chooses how long to keep the pieces; until it chooses, nothing is deleted.

This page explains the pieces and the two policies that manage them, cut and keep. It also covers two processes of one application running at once. The runnable example is [`logs_per_day`](../crates/logweaver/examples/logs_per_day.rs).

## One project per application

A project is a folder. The path you pass to `logweaver::setup!` or `logweaver::start!` names it, for example `logs/app`. Starting logging opens the project when it exists and creates it otherwise, then begins a new run in it. The project folder is created, but its parent folder must already exist. A run is the logs of one start of the application.

The runs of one application therefore follow each other in one project. Starting the application twice in one day writes two runs into the same piece.

## Pieces

A project holds piece files, each named with a sequence number and the label of its period, such as `00000003-2026-12-13.wwt`. The files sort in the order they were written. By default a new piece begins at midnight in the machine's time zone, so each local day has its own piece. A day with a clock change is 23 or 25 hours long, and the piece follows it.

Each piece can be read alone. It carries the call sites' definitions, the filter, and the span boosts in force at its start. It also carries a map from the host clock to UTC. To find a day, list the folder and take the file whose label is that date. When older pieces are gone, the pieces left still show the names of their marks.

```mermaid
flowchart LR
    d1["00000001-2026-12-11.wwt"] --> d2["00000002-2026-12-12.wwt"] --> d3["00000003-2026-12-13.wwt, being written"]
    keep["keep policy: trims from the old end"] -.-> d1
    cut["cut policy: closes a piece, begins the next"] -.-> d3
```

## The cut policy

The cut policy decides when the piece being written is closed. [`Cut`](../crates/logweaver/src/files/cut.rs) has three triggers, and any trigger that is set cuts:

| Field | Cuts when | Default |
|---|---|---|
| `period` | The time lies in a later period than the piece's first record: an hour, a day, a week from Monday, or a month, in the local zone, UTC, or a fixed offset. | A day, local |
| `bytes_max` | The piece reaches this size. | 64 MiB |
| `age_max` | This much time has passed since the piece began. | None |

The writer checks the policy at each drain, and cuts at the first drain where it is due. A wall clock set back never cuts twice for one label, because the period must be later, not only different.

Set a policy with `Setup::cut`:

```rust
use logweaver::files::{Cut, Period, Zone};

let setup = logweaver::setup!("logs/app").cut(Cut {
    period: Some(Period::Week(Zone::Utc)),
    ..Cut::default()
});
```

## The keep policy

The keep policy decides which of the oldest pieces are deleted, which is called a trim. The piece being written is never trimmed. [`Keep`](../crates/logweaver/src/files/keep.rs) has three limits, and each one set deletes the oldest pieces until it holds:

| Field | A piece goes when | Default |
|---|---|---|
| `age_max` | Its last record is older than this: the keep time. | None |
| `bytes_max` | The pieces together take more than this. | None |
| `pieces_max` | There are more pieces than this. | None |

The default keeps everything. A project grows until the application sets a keep time or another limit, so a long-running application should set one:

```rust
use exact_units::Secs;
use logweaver::files::Keep;

let setup = logweaver::setup!("logs/app").keep(Keep {
    age_max: Some(Secs::new(14 * 86_400)),
    ..Keep::default()
});
```

The writer trims after each cut and when the application calls `Logging::trim`. A start trims nothing, unless it begins the next project of a unit (below). An age is checked on both the wall clock and the host clock, so a wall clock stepped forward does not delete pieces early. Only pieces at the front are trimmed: an old piece behind a newer one waits for it.

## Rules of your own

Both policies are traits. A type that implements `CutRule` or `KeepRule` replaces the built-in policy through `Setup::cut_rule` or `Setup::keep_rule`. The rule receives the pieces' facts and the current time, then decides. The facts are the size, the times of the first and last record, and the host clock. A rule never reads or writes a file.

```rust
use logweaver::files::{KeepRule, Now, Piece};

/// Keeps the newest pieces, as many as the field holds,, whatever their size or age.
struct NewestPieces(usize);

impl KeepRule for NewestPieces {
    fn expired(&self, pieces: &[Piece], _now: &Now) -> usize {
        pieces.len().saturating_sub(self.0)
    }
}
```

`expired` returns how many pieces at the front go. `CutRule::due` says whether the piece being written is closed, and `CutRule::label` optionally names the next piece.

## Several processes of one application

Only one process writes a project at a time. A second process of the same application starts in the next free project instead of failing. The start tries at most `Setup::instances_max` projects, 16 by default. When another process holds every one, the start returns `StartError::Held`. `Logging::path` returns the project taken.

| Setup | Projects tried, in order |
|---|---|
| No instance id | `logs/app`, `logs/app_1`, `logs/app_2`, and so on |
| `instance("east")` | `logs/app-east`, `logs/app-east_1`, `logs/app-east_2`, and so on |

When processes have names of their own, such as a worker of a pool, give each one an instance id with `Setup::instance`. A restart of that instance continues its own project. The run records the instance id and how many projects were passed over.

An instance id holds letters, digits, `.`, `_`, and `-`, at most 64 bytes. The start refuses any other id.

## Builds with different file formats

A start never writes into a project that a build with another file format began. That build can go on reading its own log, and the new build writes the next numbered project. Builds of one format continue one project.

A project that cannot be opened for what it holds is left in the same way. It may be damaged, or a newer build wrote it. The run then has a log all the same.

```mermaid
flowchart TD
    A[The first project] --> B{Is it there?}
    B -->|no| C[Create it, begin the run]
    B -->|yes| D{What does the start find?}
    D -->|this build's format, free| E[Begin the run in it]
    D -->|another process writes it| F[The next project]
    D -->|another format, or damaged| G[Leave it, note it for passed_over]
    G --> F
    F --> B
    D -->|the system refuses| H["StartError::Store"]
```

- `Logging::passed_over` returns the projects left, each with its path and the reason.
- The new log begins with a record `log.passed_over` for each: a warning when the project cannot be opened, else at the info level.
- The next start tries the first project again.

These projects do not count toward `Setup::instances_max`. A start passes over at most 64 of them, then returns `StartError::NoneOpened`. An error of the system, such as a full disk or a missing permission, still fails the start with `StartError::Store`.

The keep policy of a start trims the project it writes, so it leaves the older ones on disk. In a program's standard folder (`Setup::unit`) the keep policy counts them too and removes the old ones, except those this build cannot read. Such a trim returns or keeps `TrimError::Unread`, which says how many projects were left and names the first.

## Programs that run for one line

A program such as a git hook starts thousands of times a day and logs a line or two. A start reads what earlier runs left in its project, so its time grows with their number. `Setup::unit`, which logs into the program's standard folder, therefore begins the next project once one holds 16 runs (`UNIT_RUNS_MAX`). `Setup::runs_max` sets another number or none, also for a project at a path of your own.

The name says why a project exists:

| Name | The project |
|---|---|
| `log` | The unit's first. |
| `log+1`, `log+2` | Begun after the one before was full, damaged, or of another file format. |
| `log_1`, `log_2` | Of a process that ran while others held the projects before. Its runs may overlap theirs. |
| `log_1+1` | The second project of such a process, begun after `log_1` was full. |

A run in progress keeps its project, whatever other starts do. A long-running program is cut at midnight and by size as before.

The keep policy counts all projects of the unit together. Another project counts as one piece: it goes whole, by the time its newest file was written and by the size of its files. None of them is opened for that; one is read only before it is removed. One that a process holds stays.

Such a run also ends without waiting for the disk (`Setup::outlasts`). It survives a crash of the program. A power failure may take the newest runs, but the project still opens, or the next start begins another. A run that logged an error waits for the disk.

## When a delete fails

A trim that cannot delete a file, for example because of a permission error, does not stop logging. The piece is taken off the project all the same, the failure is counted, and the application is told:

- `Logging::trim_failures` returns how many trims failed since the start.
- `Logging::take_trim_failure` returns the first error not yet taken.
- `Logging::trim` returns the error for the trim it ran.

The file stays on disk, and the next trim tries to delete it again. Logging continues in the meantime.

## Testing with a clock of your own

`Setup::now` replaces the system's time with a `NowSource` of your own, which decides every cut and trim. The example sets a clock to a noon each simulated day, so a week of cuts and trims runs in a moment. The test in `crates/logweaver/tests/it/example.rs` runs that example and checks the pieces it leaves.
