//! The collector of logweaver.
//!
//! A collector reads the rings of one or more applications and writes their runs. It outlives an application's
//! crash or OOM kill: it seals what the application wrote, records how the process ended (exit status, signal, OOM
//! kill) and samples its metrics from outside, so they continue while the application hangs.
