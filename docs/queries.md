# Query runs

`logweaver_query` answers questions about runs in a few rows each: where the time went, which spans took long, what failed, and what changed between two runs. Every query takes `logweaver_query::join::Runs`: one run, or the runs of several processes read together. A trace across processes has its own query, described in [Record work with spans](spans.md#reading-a-trace).

| Question | Query | Answer |
|---|---|---|
| Where did the time go? | `overview::Profile::read` | Time per callsite and per thread |
| Which spans took long? | `overview::Over::read` | The spans of at least a length, longest first |
| What failed? | `overview::Problem::read` | Errors and warnings per callsite, with counts and times |
| What changed? | `Profile::diff` | Each callsite's time and count before and after |
| What did one request do? | `trace::Trace::read` | A trace's tree, its critical path and its sums |

The queries group marks by their callsite's name, so runs of several processes, or of two builds, add up. A mark whose callsite has no definition in its run groups under no name. A span's length is its end less its start on its host's clock, in nanoseconds; it needs no map between clocks.

## Where the time went

`overview::Profile::read` walks every mark once and gives two tables:

- `sites`: per callsite, its marks, the lengths of its spans summed and its longest span. The callsite with the most time comes first. A span nested in another span of the same callsite counts in both.
- `threads`: per thread of each run, its marks at every depth and the time it spent in its outermost spans. Async spans belong to no thread, so they appear only in `sites`.

## Spans that took long

`overview::Over::read` takes a length and gives the spans that took at least that long, the longest first. Each comes with its mark, its callsite's name and its thread's name. The mark's span id leads on to `Runs::span` and its trace. At most `SPANS_OVER_MAX` spans are given; `matched` counts all of them. Instants take no time and are never among them.

## Errors and warnings

`overview::Problem::read` groups the marks at `Level::Error` and `Level::Warn` by level and callsite. Each group has its count, the times of its first and last mark and the message of the first, put together with its arguments. Errors come first, then the most frequent.

A `logweaver_redact::Policy` decides what a message shows of private values. `Policy::Shape` shows their kind and length, `Policy::Keep` the values. A secret value is hidden under every policy. `chrome::write` takes a policy in the same way.

The times are put on the clock the caller names. `logweaver::UTC_CLOCK` dates them; a host's clock places them among that host's marks. Each time keeps its error bound, as [Clocks of two hosts](spans.md#clocks-of-two-hosts) explains.

The spans of today's run that took 50 ms or more, and its errors and warnings:

```rust
use exact_units::Nanos;
use logweaver::UTC_CLOCK;
use logweaver_query::join::Runs;
use logweaver_query::overview::{Over, Problem};
use logweaver_redact::Policy;

let runs = Runs::new([today])?;
let slow = Over::read(&runs, Nanos::new(50_000_000))?;
let problems = Problem::read(&runs, UTC_CLOCK, &Policy::Shape)?;
```

## What changed between two runs

`Profile::diff` compares two profiles callsite by callsite. Each callsite of either profile has its time before and after; a side is `None` where the callsite has no marks. The callsites seen in one profile only come first, then the others. Within each part, the callsite whose total time changed most comes first. A renamed callsite shows as one gone and one new.

A diff of yesterday's run and today's, the ten largest changes first:

```rust
use logweaver_query::join::Runs;
use logweaver_query::overview::Profile;

let before = Profile::read(&Runs::new([yesterday])?)?;
let after = Profile::read(&Runs::new([today])?)?;
for change in before.diff(&after).iter().take(10) {
    println!("{:?}: {} ns more", change.name, change.grown());
}
```
