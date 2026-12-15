# logweaver_marks

The hot path of logweaver: callsite statics, span guards, async spans and instants, buffers per thread and their drain.

Marks are written with `error!` to `trace!`, `span!`, `async_span!` and `event!`, or by hand with a `static` callsite. A filter in `RUST_LOG`'s form (`info,ww_tape::read=trace`) selects marks by target and level, replaced at any time. A mark the filter does not select costs one load and a branch. On, a span costs two clock readings and a lock of its own thread's buffer that no other thread waits on. The crate depends on no store, so a store, a timeline or a player can mark its own work.

A mark holds 128 bytes of arguments, a warn or error mark other than an async span 255. Text or bytes past the room are cut to fit and counted, never dropped whole.

Part of [logweaver](https://github.com/romixlab/logweaver); see its README for the whole picture.
