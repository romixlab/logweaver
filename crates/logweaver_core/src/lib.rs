//! The contract of logweaver.
//!
//! Every party that writes or reads logweaver records links this crate: the capture crates, the collector, the
//! query crate and viewers. It holds the saved types only: callsite definitions (level, target, place, message and
//! the types of its fields), the record that refers to a callsite, levels, and the trace ids a span carries across
//! processes. It does no I/O and builds without `std`, for `wasm32-unknown-unknown` and bare-metal targets.
//!
//! # Saved data
//!
//! A run holds a [`CallsiteDef`] for each callsite before its first [`Record`]. A record names its callsite by
//! [`CallsiteId`], its times are [`Tick`]s of the run's clock, and its arguments stay as the capture encoded them, a
//! tag byte and a value each ([`Args`]).
//! A callsite's message is read back in [`pieces`], to put together with a record's arguments.
//!
//! The types are saved data in the wire form of `shrink_wrap`, on the wire line `w1` that `Cargo.toml` declares: runs
//! store them in files, so they left the design line before the first run was written. They change only as the
//! evolution rules of `wire_weaver` allow: fields appended with a default, variants appended, nothing renamed,
//! retyped, reordered or removed without a new wire line. A test checks the source against the newest snapshot in
//! `api_snapshots/`, which each release saves.
//!
//! # Features
//!
//! - `std`: the owned forms of the types (`CallsiteDefOwned`, `RecordOwned`), for readers that keep what they read.
#![cfg_attr(not(feature = "std"), no_std)]

mod args;
mod async_span;
mod callsite;
mod instance;
mod item;
mod level;
mod limits;
mod message;
mod privacy;
mod record;
mod trace;

pub use args::{Arg, Args, ArgsError, Value, ValueKind};
pub use async_span::{AsyncEnd, AsyncMarkItem, OpenSpanItem};
#[cfg(feature = "std")]
pub use async_span::{AsyncMarkItemOwned, OpenSpanItemOwned};
pub use callsite::{ArgKind, CallsiteDef, CallsiteId, FIELDS_MAX, FieldDef, MarkKind};
#[cfg(feature = "std")]
pub use callsite::{CallsiteDefOwned, FieldDefOwned};
pub use instance::Instance;
#[cfg(feature = "std")]
pub use instance::InstanceOwned;
pub use item::{BoostChange, BoostEnd, FilterChange, FilterOrigin, Loss, MarkItem};
#[cfg(feature = "std")]
pub use item::{BoostChangeOwned, FilterChangeOwned, LossOwned, MarkItemOwned};
pub use level::Level;
pub use limits::WriterLimits;
pub use message::{Piece, Pieces, pieces};
pub use privacy::{Privacy, SECRET_SHOWN, Shape};
#[cfg(feature = "std")]
pub use record::RecordOwned;
pub use record::{MARK_ID_SEQ_WIDTH, MARK_ID_THREAD_WIDTH, MarkId, Record, ThreadId, Tick};
pub use trace::{
    SpanId, SpanIds, SpanTrace, TRACEPARENT_ENV, TRACEPARENT_HEADER, TraceContext, TraceFlags, TraceId, TraceParent,
    TraceParentError, parse_traceparent,
};

// SOURCE_BUNDLE, the saved types' API bundle made from the source with the definitions of other crates in-line,
// SOURCE_API_HASH, its hash, and SOURCE_WIRE, the wire version of Cargo.toml: a run carries the bundle, so it decodes
// without this crate, and its tracks name the types by the hash, this crate's version and the wire version
ww_api::source_bundle!();

/// This crate and its version, as a run names it in each reference to one of its types.
pub const CRATE: ww_version::FullVersion<'static> = ww_api::full_version!();
