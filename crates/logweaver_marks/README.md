# logweaver_marks

The hot path of logweaver: callsite statics, span guards and instants, buffers per thread and their drain.

Marks are written with `error!` to `trace!`, `span!` and `event!`, or by hand with a `static` callsite. A mark costs one load while marks are off. On, a span costs two clock readings and a lock of its own thread's buffer that no other thread waits on. The crate depends on no store, so a store, a timeline or a player can mark its own work.

Part of [logweaver](https://github.com/romixlab/logweaver); see its README for the whole picture.
