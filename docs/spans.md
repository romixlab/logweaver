# Record work with spans

A span records a stretch of work: its name, its start, its end, and its fields. This page explains the two kinds of span that `logweaver_marks` offers, when to use each one, and how each appears on the timeline.

| | Thread span | Async span |
|---|---|---|
| Macro | `span!` | `async_span!` |
| Suits | Code that runs on one thread from start to end | Work that waits: a remote call, a device command, an approval |
| Guard | Stays on its thread | Is `Send`: it crosses `.await` and threads |
| Ends | At `end_span!`, or when the guard drops | At `end_span!`, or when the guard drops |
| Fields at the end | Declared `_`, set in `end_span!` or while open | Declared `_`, set in `end_span!` |
| On the timeline | Nested in the spans of its thread | On a lane of its own |

## Thread spans

A thread span starts at `span!` and ends when its guard drops. Spans opened while the guard is held nest in it, so the timeline shows them as a stack.

```rust
let piece = 7_u64;
let read = logweaver_marks::span!("store.read", piece, bytes: u64 = 4096);
// ... the read ...
drop(read);
```

The guard is not `Send`, because a stack belongs to one thread. The compiler therefore refuses a thread span held across `.await` in a future that may move between threads.

### Fields known at the end

Some fields of a thread span are known only when its work is done: the sums of its parts, a count, an outcome. Declare each with the value `_` at the start, and set it with `end_span!` on the same thread:

```rust
let chunk = logweaver_marks::span!("chunk", chunk: u64 = 3, decode_ns: u64 = _, infer_ns: u64 = _);
// ... the decode and the inference, timed by the code ...
logweaver_marks::end_span!(chunk, decode_ns, infer_ns);
```

While the span is open, `Marker::field` sets such a field through the guard, by its name. The span writes its record when it ends, at `end_span!` or when the guard drops, so the record holds every field set until then. A field that the code never sets is absent from the record. Set each field once: the record keeps both values of a field set twice.

## Async spans

An async span measures work that waits and that no single thread owns. A tool call that waits minutes for an approval is an example. The guard, `AsyncSpan`, may be held over `.await`, moved to another thread, and ended there.

The outcome of such work is known only at its end. Declare a field with the value `_` at the start, and set it with `end_span!`:

```rust
let call = logweaver_marks::async_span!("mcp.call", "{tool} was {outcome}", tool = "deploy", outcome: str = _);
std::thread::spawn(move || {
    // ... wait for the answer ...
    logweaver_marks::end_span!(call, outcome = "approved");
});
```

Fields at the end are typed as fields at the start are, for both kinds of span. `end_span!` finds each field by its name among those the span declares. A name the span does not declare, or a value of another kind, is a mistake in the code: a debug build panics. A release build counts an unknown name as a lost argument.

The span starts on one thread and ends on another, and its record goes into the buffer of the thread that ended it:

```mermaid
sequenceDiagram
    participant A as Thread A
    participant O as Open spans
    participant B as Thread B
    participant W as Writer
    A->>O: async_span! lists the span
    A->>B: the guard moves
    W->>O: at a seal, reads what is open
    B->>O: end_span! takes the span off the list
    B->>W: the record, with its outcome
```

## Spans around a future

`in_future` runs a future inside an async span and ends the span when the future is ready. `in_future_with` also takes a closure, which receives the span and the output and ends the span with its outcome:

```rust
let answered = logweaver_marks::async_span!("mcp.call", tool = "deploy", ok: bool = _)
    .in_future_with(answer(), |call, answer| logweaver_marks::end_span!(call, ok = answer.is_ok()))
    .await;
```

A boost inside spans raises the filter only within spans of one name. For an async span, it raises the marks made while the future is polled, on whichever thread polls it.

## How a span ends

Every recorded async span states how it ended. A cancelled call is therefore distinct from an answered one.

| End | Meaning |
|---|---|
| Ended | `end_span!`, `AsyncSpan::end`, or a future that became ready ended it. |
| Dropped | The guard was dropped before that: its future was cancelled, or the code returned early or panicked. |
| Open | The work was still in flight when the run was finished. |

A process that is killed cannot finish its run. To cover this case, the writer lists the async spans open at each seal on the state track `logweaver.open_spans`, once a second by default. Entries left on that track name the work that was in flight at the last seal.

The list holds at most 1,024 open spans for each thread that opened them. A span past that limit is still recorded when it ends, and `Counts::unlisted` counts it.

## Async spans on the timeline

Async spans overlap freely, so they do not fit into a thread's stack. They have lanes of their own, which carry the thread name `async`. Each span goes onto the first lane that was free when the span started. The number of lanes therefore shows how much work was in flight at once. The tooltip names the thread that opened the span and states how the span ended.

Marks made during the work stay on the lanes of their own threads. To connect one to an async span, name the span as its cause with `AsyncSpan::id` and `Marker::caused_by`.

## What a span costs

A span that the filter does not select costs one load and one comparison, for both kinds. The values of its fields are not computed, neither at the start nor at the end.

A recorded async span costs more than a recorded thread span, because it is also listed as open. A field set at the end costs a search of the span's fields by name. The benchmark `marks` holds both kinds of span to the same limits, also with a field set at the end. The limits are 100 ns on one thread, and 150 ns on four threads at once. The limits leave out the clock readings.
