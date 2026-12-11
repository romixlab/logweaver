# logweaver_tracing

A tracing subscriber that records the spans and events of libraries as logweaver marks.

Libraries that report through `tracing` land in the same buffers per thread as the application's own marks, on one timeline. Off, a `tracing` macro costs what it costs without a subscriber. On, ids and span state come from a block and a shard per thread, so threads that trace at once share no lock. The subscriber does not stack with `tracing_subscriber`'s fmt layer yet.

Part of [logweaver](https://github.com/romixlab/logweaver); see its README for the whole picture.
