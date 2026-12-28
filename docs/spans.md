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

### Waits worth a span only when long

`since` takes the start of a wait, and `end_past` records it as a span once it lasted long enough:

```rust
static WAIT: Callsite = Callsite::span("store.lock.wait");

let wait = logweaver_marks::since(&WAIT);
let runs = lock.lock();
wait.end_past(Nanos::new(10_000), |_| ());
```

The thread must be blocked in between: a wait in which it made a mark is refused and counted.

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

## Traces across processes

A trace is the work of one request across threads and processes. It follows the W3C Trace Context standard, so other tools read the same ids. A trace has a 16-byte trace id, and each span in it has an 8-byte span id. A span that continues work from another process names that process's span as its remote parent.

A span joins a trace in one of two ways. `Marker::new_trace` starts a new trace at the span. `Marker::trace_parent` continues a trace from a context that another process or thread handed on. The spans nested in such a span on its thread belong to its trace without recording anything more. An async span takes the trace of the thread that opened it, and lends that trace to the thread that polls it.

`Marker::context` gives the context to hand on: the trace id, the span's own id, and the trace flags. The work that receives the context passes it to `trace_parent` of its first span:

```rust
let mut request = logweaver_marks::span!("request");
request.trace_parent(caller.as_ref());
let handed_on = request.context();
```

The context travels in one of these carriers:

| Carrier | The caller sets | The receiving span takes |
|---|---|---|
| HTTP | the `traceparent` header, as `TraceParent(context).to_string()` writes it | `parse_traceparent` of the header |
| WireWeaver call | `CallContext::local().with_trace(context)` for the call | `CallContext::trace` in the handler |
| Child process | the `TRACEPARENT` environment variable, written the same way | `trace::from_env` |
| Queue message | a field `trace: Option<TraceContext>` of the message | the field |

The filter server of `logweaver_remote` uses the WireWeaver carrier. A call that changes the filter is a span that continues the caller's trace. The tool's call and the change it made are then one trace.

### What a run stores

A span's id costs nothing to record. It is the span's mark id combined with a random key of the process, and the run stores the key once on the track `logweaver.span_ids`. A reader that holds the key turns a span id back into its mark.

Only a span that starts or continues a trace records the trace itself: its trace id, its remote parent, and the flags. Each lane also carries two values per mark, which eventfull stores as relations:

- `trace.span` is the mark's span id.
- `trace.parent` is the mark's remote parent, or 0 for none.

Runs of two processes therefore join by value: the child's `trace.parent` equals the parent's `trace.span`.

A thread can be in at most 16 nested traces at once. A span past that limit records no trace, and the run counts it as untraced.

### Runs read together

`logweaver_query::join::Runs` reads the runs of several processes together. A run's chain may come from a project file or from memory. It answers these lookups:

- `span` finds the mark that holds a span id, in any of the runs.
- `remote_parent` finds the span a mark continues its trace from. The answer is `Parent::Absent` with the id when the parent's run is not among those given.
- `continued_by` lists the marks in every run whose remote parent is a given span.
- `links` and `enclosing` follow fan-in, described below.

A span id names its thread, so `span` searches only that thread's lanes and the async lanes. `continued_by` searches every lane. The values are stored beside the items, with no index, so each lookup scans the chunks of the lanes it searches.

The scan has a cap:

- A lane is scanned up to eventfull's `RELATION_SCAN_CHUNKS_MAX` chunks, 4096.
- With 4096 marks to a chunk, that is about 16 million marks of one thread at one depth.
- A lane longer than that refuses the lookup instead of answering in part.
- An index of the values in ww_tape will lift the cap (PROP-5).

### Fan-in

Some spans serve several requests at once, such as a batch or a merge of streams. Such a span continues at most one of the requests' traces. It names each other request by a link: a mark nested in it whose `trace_parent` is that request's context. An instant is the cheapest link:

```rust
static LINK: Callsite = Callsite::instant("batch.link");

let mut batch = logweaver_marks::span!("batch");
batch.trace_parent(Some(&first));
for request in &rest {
    logweaver_marks::instant(&LINK).trace_parent(Some(request));
}
```

`Runs::links` lists the links of a span. From the side of a request, `continued_by` finds the link, and `enclosing` gives the span that holds it. Links work only for thread spans, since an async span has no lane of nested marks.

### Clocks of two hosts

A run's lanes are on its host's monotonic clock, which counts from boot. Its key names the host and the boot: on Linux it is the boot id folded to 64 bits (`logweaver::host_clock_key`). Runs of one boot share the clock. Runs of two hosts have two clocks, so a reader never takes one for the other. Where the boot id cannot be read, as off Linux, the key is the fixed `HOST_CLOCK`.

Each run maps its host clock to UTC, so two hosts' runs always meet within the error of their wall clocks. A request to another host and its reply give a closer map, from four readings of the two clocks:

```mermaid
sequenceDiagram
    participant H as This host
    participant P as Peer
    Note over H: sent = host_tick()
    H->>P: request
    Note over P: peer_received
    Note over P: peer_replied
    P->>H: reply with the peer's key and readings
    Note over H: received = host_tick()
```

The peer's clock at the middle of the trip is then known within half the round trip, less the time the peer held the request. The reply carries the peer's `host_clock_key` and its two readings of `host_tick`:

```rust
use logweaver::peers::{RoundTrip, round_trip};

let sent = logweaver::host_tick();
let reply = call(peer, request);
let received = logweaver::host_tick();
round_trip(RoundTrip {
    peer: reply.clock,
    sent,
    peer_received: reply.received,
    peer_replied: reply.replied,
    received,
});
```

A lease beat that is answered each second gives such a trip each second.

The writer keeps a map track from its host clock to each peer's clock, for up to `PEERS_MAX` peers. It writes a segment between each two trips in a row, through their middles. The segment's error bound is the larger of the two trips' bounds. The bound holds while the two clocks' rates stay the same between the trips, as a crystal's rate does over seconds. The last trip holds at its middle only, and the writer writes it when it finishes.

The queue to the writer holds `ROUND_TRIPS_MAX` trips. The run counts each trip it does not write as `Loss::RoundTrips`:

- a trip that found the queue full;
- a trip to a peer past `PEERS_MAX`;
- a trip whose readings go back.

### Reading a trace

`logweaver_query::trace::Trace::read` takes a trace id and the runs of every process the trace went through, as `Runs` holds them. It answers with the trace as a tree of nodes, one node per mark. The marks that record the trace's id start the walk. From each node it takes, in this order:

- the marks nested in it on its thread, unless they record another trace;
- the marks that continue the trace from it, in any run;
- the marks of its process that name it as their cause (`Marker::caused_by`), unless they record another trace.

```mermaid
flowchart LR
    job["job (home, main thread)"] -- nested --> plan["job.plan"]
    job -- continued --> unit["node.unit (node process)"]
    unit -- nested --> chunk1["node.chunk 0"]
    unit -- nested --> chunk2["node.chunk 1"]
    job -- caused --> worker["job.worker (home, worker thread)"]
```

A mark that continues the trace from a span none of the runs holds becomes a root of its own, `Joined::Root` with that span's id. A mark nested in a poll of an async span records nothing of the async span. A reader finds it only when it names the async span as its cause.

The tree is on one clock: the host clock of the run of its first root. `logweaver_query::align::Clocks` puts the other hosts' marks on it. Where the runs hold a map track between the two hosts, that map is used. Elsewhere the route goes through UTC.

Each node keeps the error bound of its start and end. Runs of one boot need no map.

Each node has two times:

- `total`: its end less its start, on its own clock;
- `self_time`: the time between its start and end when none of its children ran, on the trace's clock.

`Trace::critical_path` walks a node's subtree back from its end. Of the children that end before where it stands, the one that ends last is on the path, clipped to where the walk stands. The walk enters it, then goes on from its start.

A child that starts before its parent is clipped to the parent's start. Stretches that no child covers are the node's own. The answer is a list of steps in order of time, which together cover the node from start to end.

`Trace::sums` groups the nodes by callsite and the values of the fields it is given, with counts, total and self time. A node without a field takes the value of the nearest node above it that has one. Work split into chunks on another machine therefore groups under the pass and the machine that its unit of work names. A `Policy` decides what the keys show of private values, and nodes with the same shown key are one group. `Policy::Shape` hides an unmarked text such as `pc`, `Policy::Keep` shows it:

```rust
use logweaver_query::{join::Runs, trace::Trace};
use logweaver_redact::Policy;

let runs = Runs::new([home, node])?;
let Some(trace) = Trace::read(&runs, trace_id)? else {
    return Ok(()); // no mark of the runs records the trace
};
for &root in &trace.roots {
    let path = trace.critical_path(root);
}
let sums = trace.sums(&["pass", "pc"], &Policy::Shape);
```

## What a span costs

A span that the filter does not select costs one load and one comparison, for both kinds. The values of its fields are not computed, neither at the start nor at the end.

A recorded async span costs more than a recorded thread span, because it is also listed as open. A field set at the end costs a search of the span's fields by name. The benchmark `marks` holds both kinds of span to the same limits, also with a field set at the end. The limits are 100 ns on one thread, and 150 ns on four threads at once. The limits leave out the clock readings.
