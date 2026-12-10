//! The shared-memory ring between an application and its collector.
//!
//! The application writes encoded records into a ring that the collector maps too, so a crash of the application
//! loses nothing it has written. The collector reads the ring, learns that the writer died from a lock the writer
//! held, and seals what is left.
