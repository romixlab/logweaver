# logweaver_tracing

A tracing subscriber and layer that record the spans and events of libraries as logweaver marks.

Libraries that report through `tracing` land in the same buffers per thread as the application's own marks, on one timeline. The crate offers two forms:

- `MarksSubscriber` is a subscriber of its own and costs the least. Off, a `tracing` macro costs what it costs without a subscriber. On, span state sits in atomics of a slab per thread, so spans are made, entered, and closed without a lock.
- `layer()` is a `tracing_subscriber` layer over a Registry. It stacks with the `fmt` layer, so an application keeps its console output and records the same spans and events into a run. The marks' filter is the stack's global filter: `fmt` prints what the run records. A warm span allocates nothing.
- `layer_own_filter()` is the same layer behind a per-layer filter of its own. `fmt` prints what its own filter selects, whatever the run records. `tracing`'s per-layer filters cost each span about 40 ns more.

In every form, the marks' filter (`LOGWEAVER_LOG`, `set_filter`), the byte budgets per target, and the level boosts decide what is recorded. A replace of the filter and each start and end of a boost reach `tracing`'s callsites at once.

| Form | `fmt` prints | An `info_span!` on 1 thread, net of the clock (M1, Linux) |
|---|---|---|
| `MarksSubscriber` | (no `fmt`) | 41 ns |
| `layer()` | what the run records | 86 to 98 ns; BENCH-1's limit is 100 ns |
| `layer_own_filter()` | what its own filter selects | 130 to 143 ns; no limit |

Pick `layer()` unless the console must show what the run leaves out.

## Console output and a project file

The example below records the spans and events that `LOGWEAVER_LOG` selects into a run of a new project file, and prints the same with `fmt`. `logweaver::start!` opens the run and starts a drain thread that writes the marks into it every 10 ms. `finish` drains once more and closes the run; a drop of the guard does the same.

```rust
use std::error::Error;
use std::path::PathBuf;

use tracing_subscriber::layer::SubscriberExt;

fn main() -> Result<(), Box<dyn Error>> {
    let path = PathBuf::from(std::env::args_os().nth(1).ok_or("the project file to write")?);

    let subscriber = tracing_subscriber::registry()
        .with(tracing_subscriber::fmt::layer())
        .with(logweaver_tracing::layer());
    tracing::subscriber::set_global_default(subscriber)?;
    let logging = logweaver::start!(&path)?;

    for piece in 0..3_u64 {
        let _read = tracing::info_span!("read", piece).entered();
        tracing::info!(bytes = 4096_u64, "read a piece");
    }

    logging.finish()?;
    Ok(())
}
```

The same program is [`examples/fmt_and_file.rs`](examples/fmt_and_file.rs). Run it with `LOGWEAVER_LOG=info cargo run -p logweaver_tracing --example fmt_and_file -- app.wwt`.

## Beside an `EnvFilter`

An application with its own stack keeps it and adds `layer()`. An `EnvFilter` added with `.with(...)` is a global filter as well, so two filters decide for every layer:

| Stack | `fmt` prints | The run records |
|---|---|---|
| `EnvFilter` (`RUST_LOG`), `fmt`, `layer()` | what both filters select | what both filters select |
| `fmt` behind `.with_filter(EnvFilter)`, `layer_own_filter()` | what `RUST_LOG` selects | what `LOGWEAVER_LOG` selects |

With `RUST_LOG=debug` and `LOGWEAVER_LOG=info`, the first stack prints and records info alone; so it does with the two swapped. The second prints debug and records info.

Part of [logweaver](https://github.com/romixlab/logweaver); see its README for the whole picture.
