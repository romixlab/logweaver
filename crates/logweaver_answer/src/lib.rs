//! Questions about logs and their answers, as types that travel between PCs.
//!
//! A [`Question`] is a window, what it is about ([`About`]) and what is wanted ([`Wanted`]). An [`Answer`] holds what
//! was found and its [`Gap`]s: what could not be read, what was cut and what is not known. A relay sends both as they
//! are; the types carry their wire form (`shrink_wrap`) and write themselves as JSON (`serde`).
//!
//! # Private values
//!
//! A question never says what its asker may see: whoever answers decides that ([`Sight`]), and the answer states it.
//! A value the asker may not see is replaced by its shape before it enters a [`Line`], so an answer holds no private
//! value that was not granted. A filter matches what the asker may see, never what is hidden from them.
//!
//! # Evolution
//!
//! The types are on wire line `w1`: fields are appended with a default and variants appended, so PCs with different
//! versions understand each other.

mod answer;
mod hex;
mod kind;
mod line;
mod question;
mod time;

// The wire derive asks that a type with text or lists is named `...Owned`; there is no borrowed form to tell it from
pub use answer::{
    AnswerOwned as Answer, BesideOwned as Beside, Burst, CauseOwned as Cause, ChangeOwned as Change,
    FailureOwned as Failure, GapOwned as Gap, HistoryOwned as History, LaneUseOwned as LaneUse,
    LanesUseOwned as LanesUse, LinkOwned as Link, LinkedOwned as Linked, LostByOwned as LostBy, PaceOwned as Pace,
    QuietOwned as Quiet, RunEnd, RunInfoOwned as RunInfo, ShareOwned as Share, Since, SlowOwned as Slow,
    ThreadUseOwned as ThreadUse,
};
pub use kind::KindOwned as Kind;
pub use line::{FieldOwned as Field, LineOwned as Line, PlaceOwned as Place, Repeats, ShownOwned as Shown, SourceKind};
pub use question::{
    AboutOwned as About, FieldIsOwned as FieldIs, Limits, Order, QuestionOwned as Question, Sight, Wanted,
};
pub use time::{Utc, Window};
