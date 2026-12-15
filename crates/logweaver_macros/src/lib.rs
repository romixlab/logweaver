//! The proc macros behind the logging macros of `logweaver_marks`.
//!
//! Use them through `logweaver_marks`' `error!` to `trace!`, `span!`, `async_span!`, `end_span!` and `event!`: those
//! `macro_rules!` wrappers pass the path of `logweaver_marks` in as their first token, and every path of an expansion starts with it. The grammar
//! and what each call expands to are documented there.
//!
//! A call expands to a `static` callsite built with the const builders of `Callsite`, the mark, and one setter per
//! field, run only while the mark is recorded. A field's index is its place in the call, and its kind is declared
//! (`bytes: u64 = n`) or left to the value (`ArgKind::Any`, the value's own tag says which).

mod expand;
mod input;
mod message;

use proc_macro::TokenStream;

use crate::input::Form;

/// A log event at a level: `log!(path, Level; [name: "name",] "message" [, field]*)`.
#[proc_macro]
pub fn log(input: TokenStream) -> TokenStream {
    expand::expand(input.into(), Form::Log).into()
}

/// A span: `span!(path; [Level::X,] "name" [, "message"] [, field]*)`, the guard as its value. A field `name = _`
/// is set later, at the end.
#[proc_macro]
pub fn span(input: TokenStream) -> TokenStream {
    expand::expand(input.into(), Form::Span).into()
}

/// An async span: `async_span!(path; [Level::X,] "name" [, "message"] [, field]*)`, the guard as its value. A field
/// `name = _` is set at the end.
#[proc_macro]
pub fn async_span(input: TokenStream) -> TokenStream {
    expand::expand(input.into(), Form::Async).into()
}

/// The end of a thread span or an async span: `end_span!(path; span [, field]*)`.
#[proc_macro]
pub fn end_span(input: TokenStream) -> TokenStream {
    expand::expand_end(input.into()).into()
}

/// An instant: `event!(path; [Level::X,] "name" [, "message"] [, field]*)`.
#[proc_macro]
pub fn event(input: TokenStream) -> TokenStream {
    expand::expand(input.into(), Form::Event).into()
}
