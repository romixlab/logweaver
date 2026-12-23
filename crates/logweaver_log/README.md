# logweaver_log

A `log::Log` that records the log calls of libraries as logweaver marks.

Libraries that report through the `log` facade land in the same buffers per thread as the application's own marks, on one timeline. `logweaver_log::init()` installs the logger:

```rust
logweaver_log::init()?;
logweaver_marks::set_filter(logweaver_marks::Filter::from_env()?);
```

- Each `log` call site becomes a callsite at its first record: its target, file, line, level and static message. A message without arguments is the callsite's message; a formatted one goes into the record's `message` field, at most `TEXT_MAX` bytes.
- Key-values (`log::info!(bytes = 4096; "read")`) are the callsite's fields: numbers, booleans and text as they are, other values formatted.
- The marks' filter (`LOGWEAVER_LOG`, `set_filter`), the byte budgets per target and the level boosts decide what is recorded. `log`'s maximum level follows them, so a call finer than every selected level costs what `log` makes it cost: a load and a comparison.
- A warm call allocates nothing.

## Beside `tracing`

A process has one `log` logger, so `log` records take one route:

- `logweaver_log`: `log` records straight onto marks, the cheaper route. `tracing` events go through `logweaver_tracing`'s subscriber or layer.
- `tracing_log::LogTracer` as the logger instead: `log` records become `tracing` events, recorded by `logweaver_tracing` and seen by every other `tracing` layer, such as `fmt`.

`tracing`'s `log-always` feature hands each `tracing` event to `log` as well, which records it twice on the first route. Without it, each event is recorded once.

Part of [logweaver](https://github.com/romixlab/logweaver); see its README for the whole picture.
