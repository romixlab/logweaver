//! A macro call as written: the crate's path, the level, the name, the message and the fields.

use proc_macro2::{Ident, Span, TokenTree};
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

/// A field of a call: `name`, `name = value`, `name: kind` or `name: kind = value`.
pub(crate) struct FieldArg {
    /// Its name.
    pub name: Ident,
    /// Its declared kind; `None` leaves it to the value.
    pub kind: Option<Kind>,
    /// Its value; the variable of its name when the call gives none.
    pub value: Expr,
}

impl FieldArg {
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
            value,
        }
    }
}

impl Parse for FieldArg {
    fn parse(input: ParseStream<'_>) -> syn::Result<Self> {
        let name: Ident = input.parse()?;
        let kind = if input.parse::<Option<Token![:]>>()?.is_some() {
            let kind: Ident = input.parse()?;
            let named = Kind::named(&kind.to_string()).ok_or_else(|| {
                syn::Error::new(
                    kind.span(),
                    format!("`{kind}` is not a field's kind: u64, i64, f64, bool, str or bytes"),
                )
            })?;
            Some(named)
        } else {
            None
        };
        let field = if input.parse::<Option<Token![=]>>()?.is_some() {
            Self {
                name,
                kind,
                value: input.parse()?,
            }
        } else {
            Self {
                kind,
                ..Self::captured(name)
            }
        };
        Ok(field)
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
            Form::Span | Form::Event => named_head(input)?,
        };
        if name.value().is_empty() {
            return Err(syn::Error::new(name.span(), "a callsite's name is not empty"));
        }
        let fields = if input.is_empty() {
            Vec::new()
        } else {
            input.parse::<Token![,]>()?;
            Punctuated::<FieldArg, Token![,]>::parse_terminated(input)?
                .into_iter()
                .collect()
        };
        Ok(Self {
            krate,
            level,
            name,
            message,
            fields,
        })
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
