//! A macro call as written: the crate's path, the level, the name, the message and the fields.

use proc_macro2::{Ident, Span, TokenTree};
use syn::ext::IdentExt as _;
use syn::parse::{Parse, ParseStream};
use syn::punctuated::Punctuated;
use syn::{Expr, LitStr, Path, Token};

/// Which macro was called.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Form {
    /// `error!` to `trace!`: an instant with a message, its level in the macro's name.
    Log,
    /// `span!`: a span, the guard as the call's value.
    Span,
    /// `async_span!`: an async span, the guard as the call's value.
    Async,
    /// `event!`: an instant with a name.
    Event,
}

/// The levels as `logweaver_marks::Level` names its variants.
const LEVELS: [&str; 5] = ["Error", "Warn", "Info", "Debug", "Trace"];

/// The kind a field declares, as `logweaver_marks::ArgKind` and `logweaver_marks::kind` name it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Kind {
    /// `u64`.
    U64,
    /// `i64`.
    I64,
    /// `f64`.
    F64,
    /// `bool`.
    Bool,
    /// `str`.
    Str,
    /// `bytes`.
    Bytes,
}

impl Kind {
    /// The kind named `name` in a field: `u64`, `i64`, `f64`, `bool`, `str` or `bytes`.
    fn named(name: &str) -> Option<Self> {
        Some(match name {
            "u64" => Self::U64,
            "i64" => Self::I64,
            "f64" => Self::F64,
            "bool" => Self::Bool,
            "str" => Self::Str,
            "bytes" => Self::Bytes,
            _ => return None,
        })
    }

    /// Its variant of `ArgKind` and its type of `kind`.
    pub(crate) const fn variant(self) -> &'static str {
        match self {
            Self::U64 => "U64",
            Self::I64 => "I64",
            Self::F64 => "F64",
            Self::Bool => "Bool",
            Self::Str => "Str",
            Self::Bytes => "Bytes",
        }
    }
}

/// Who may see a field's values, as `logweaver_marks::Privacy` names it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Mark {
    /// `plain`.
    Plain,
    /// `private`.
    Private,
    /// `secret`.
    Secret,
}

impl Mark {
    /// The mark named `name` after a field's kind: `plain`, `private` or `secret`.
    fn named(name: &str) -> Option<Self> {
        Some(match name {
            "plain" => Self::Plain,
            "private" => Self::Private,
            "secret" => Self::Secret,
            _ => return None,
        })
    }

    /// Its variant of `Privacy`.
    pub(crate) const fn variant(self) -> &'static str {
        match self {
            Self::Plain => "Plain",
            Self::Private => "Private",
            Self::Secret => "Secret",
        }
    }
}

/// A field of a call: `name [= value]` or `name: kind [plain|private|secret] [= value]`; the value `_` is set at the
/// span's end.
pub(crate) struct FieldArg {
    /// Its name.
    pub name: Ident,
    /// Its declared kind; `None` leaves it to the value.
    pub kind: Option<Kind>,
    /// The mark after its kind, and the word as written; `None` when the call does not say.
    pub privacy: Option<(Mark, Ident)>,
    /// Its value; the variable of its name when the call gives none.
    pub value: Expr,
}

impl FieldArg {
    /// The name its callsite declares: a raw identifier's without its `r#`, as `tracing` names a field.
    pub(crate) fn declared_name(&self) -> String {
        self.name.unraw().to_string()
    }

    /// Whether its value is `_`.
    pub(crate) fn is_unset(&self) -> bool {
        matches!(self.value, Expr::Infer(_))
    }

    /// Whether it is marked `secret`: its value never goes into the mark.
    pub(crate) const fn is_secret(&self) -> bool {
        matches!(self.privacy, Some((Mark::Secret, _)))
    }

    /// A field `name` whose value is the variable of that name.
    pub(crate) fn captured(name: Ident) -> Self {
        let value = Expr::Path(syn::ExprPath {
            attrs: Vec::new(),
            qself: None,
            path: Path::from(name.clone()),
        });
        Self {
            name,
            kind: None,
            privacy: None,
            value,
        }
    }
}

impl Parse for FieldArg {
    fn parse(input: ParseStream<'_>) -> syn::Result<Self> {
        let name: Ident = input.parse()?;
        let (kind, privacy) = if input.parse::<Option<Token![:]>>()?.is_some() {
            (Some(declared_kind(input, &name)?), declared_privacy(input)?)
        } else {
            (None, None)
        };
        let captured = Self {
            kind,
            privacy,
            ..Self::captured(name)
        };
        if input.parse::<Option<Token![=]>>()?.is_none() {
            return Ok(captured);
        }
        Ok(Self {
            value: input.parse()?,
            ..captured
        })
    }
}

/// The kind after the colon of field `name`.
fn declared_kind(input: ParseStream<'_>, name: &Ident) -> syn::Result<Kind> {
    let word: Ident = input.parse()?;
    let written = word.to_string();
    Kind::named(&written).ok_or_else(|| {
        let refused = if Mark::named(&written).is_some() {
            format!("`{word}` comes after the field's kind: `{name}: str {word}`")
        } else {
            format!("`{word}` is not a field's kind: u64, i64, f64, bool, str or bytes")
        };
        syn::Error::new(word.span(), refused)
    })
}

/// The mark after a field's kind, if there is one.
fn declared_privacy(input: ParseStream<'_>) -> syn::Result<Option<(Mark, Ident)>> {
    if !input.peek(Ident::peek_any) {
        return Ok(None);
    }
    let word = Ident::parse_any(input)?;
    match Mark::named(&word.to_string()) {
        Some(mark) => Ok(Some((mark, word))),
        None => Err(syn::Error::new(
            word.span(),
            format!("`{word}` does not say who may see the field's values: plain, private or secret"),
        )),
    }
}

/// A macro call: what the wrapper passed in and what the user wrote.
pub(crate) struct Call {
    /// The path of `logweaver_marks`, the wrapper's `$crate`.
    pub krate: TokenTree,
    /// The level, a variant of `Level`.
    pub level: Ident,
    /// The callsite's name.
    pub name: LitStr,
    /// The message, when the call has one.
    pub message: Option<LitStr>,
    /// The fields in the order of the call.
    pub fields: Vec<FieldArg>,
}

/// A call's level, name and message.
type Head = (Ident, LitStr, Option<LitStr>);

impl Call {
    /// Parses a call of `form`.
    pub(crate) fn parse(input: ParseStream<'_>, form: Form) -> syn::Result<Self> {
        let krate: TokenTree = input.parse()?;
        let (level, name, message) = match form {
            Form::Log => log_head(input)?,
            Form::Span | Form::Async | Form::Event => named_head(input)?,
        };
        if name.value().is_empty() {
            return Err(syn::Error::new(name.span(), "a callsite's name is not empty"));
        }
        let fields = fields(input)?;
        if matches!(form, Form::Log | Form::Event) {
            refuse_unset(&fields)?;
        }
        Ok(Self {
            krate,
            level,
            name,
            message,
            fields,
        })
    }
}

/// An `end_span!` call: what the wrapper passed in, the span and the fields set at its end.
pub(crate) struct End {
    /// The path of `logweaver_marks`, the wrapper's `$crate`.
    pub krate: TokenTree,
    /// The span.
    pub span: Expr,
    /// The fields in the order of the call.
    pub fields: Vec<FieldArg>,
}

impl Parse for End {
    fn parse(input: ParseStream<'_>) -> syn::Result<Self> {
        let krate: TokenTree = input.parse()?;
        input.parse::<Token![;]>()?;
        let span: Expr = input.parse()?;
        let fields = fields(input)?;
        refuse_unset(&fields)?;
        refuse_marked(&fields)?;
        Ok(Self { krate, span, fields })
    }
}

/// The fields that end a call, each after a comma.
fn fields(input: ParseStream<'_>) -> syn::Result<Vec<FieldArg>> {
    if input.is_empty() {
        return Ok(Vec::new());
    }
    input.parse::<Token![,]>()?;
    let fields = Punctuated::<FieldArg, Token![,]>::parse_terminated(input)?;
    Ok(fields.into_iter().collect())
}

/// Refuses a field without a value: only a span sets one later.
fn refuse_unset(fields: &[FieldArg]) -> syn::Result<()> {
    match fields.iter().find(|field| field.is_unset()) {
        None => Ok(()),
        Some(field) => Err(syn::Error::new_spanned(
            &field.value,
            format!(
                "the field `{}` needs a value: only `span!` and `async_span!` take `_`, for a field set at the span's end",
                field.name
            ),
        )),
    }
}

/// Refuses a field with a mark at a span's end: the span's declaration, written before, says who may see it.
fn refuse_marked(fields: &[FieldArg]) -> syn::Result<()> {
    match fields.iter().find_map(|field| field.privacy.as_ref()) {
        None => Ok(()),
        Some((_, word)) => Err(syn::Error::new(
            word.span(),
            format!("`{word}` belongs where `span!` or `async_span!` declares the field, not at the span's end"),
        )),
    }
}

/// A log macro's `, Level; [name: "name",] "message"`; the message names the callsite without a name.
fn log_head(input: ParseStream<'_>) -> syn::Result<Head> {
    input.parse::<Token![,]>()?;
    let level: Ident = input.parse()?;
    input.parse::<Token![;]>()?;
    let name = log_name(input)?;
    let message = string(input, "the message, a string literal")?;
    Ok((level, name.unwrap_or_else(|| message.clone()), Some(message)))
}

/// A span's or an instant's `; [Level::X,] "name" [, "message"]`.
fn named_head(input: ParseStream<'_>) -> syn::Result<Head> {
    input.parse::<Token![;]>()?;
    let level = level(input)?;
    let name = string(input, "the name, a string literal: \"store.read\"")?;
    let message = if input.peek(Token![,]) && input.peek2(LitStr) {
        input.parse::<Token![,]>()?;
        Some(input.parse()?)
    } else {
        None
    };
    Ok((level, name, message))
}

/// A string literal, or an error that says it is `what`.
fn string(input: ParseStream<'_>, what: &str) -> syn::Result<LitStr> {
    if input.peek(LitStr) {
        input.parse()
    } else {
        Err(input.error(format!("expected {what}")))
    }
}

/// The optional `name: "name",` before a log macro's message.
fn log_name(input: ParseStream<'_>) -> syn::Result<Option<LitStr>> {
    let fork = input.fork();
    match fork.parse::<Ident>() {
        Ok(key) if key == "name" && fork.peek(Token![:]) => {}
        _ => return Ok(None),
    }
    input.parse::<Ident>()?;
    input.parse::<Token![:]>()?;
    let name = string(input, "the name, a string literal: \"store.read\"")?;
    input.parse::<Token![,]>()?;
    Ok(Some(name))
}

/// The optional `Level::X,` before the name of a span or an instant; `Info` without one.
fn level(input: ParseStream<'_>) -> syn::Result<Ident> {
    if input.peek(LitStr) {
        return Ok(Ident::new("Info", Span::call_site()));
    }
    let path: Path = input.parse()?;
    let last = path.segments.last().map(|s| s.ident.clone());
    let level = last
        .filter(|l| LEVELS.contains(&l.to_string().as_str()))
        .ok_or_else(|| {
            syn::Error::new_spanned(
                &path,
                "expected a level, `Level::Error` to `Level::Trace`, or the name, a string literal",
            )
        })?;
    input.parse::<Token![,]>()?;
    Ok(level)
}
