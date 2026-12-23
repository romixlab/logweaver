//! A call's expansion: the callsite static, the mark, and one setter per field while the mark is recorded.

use proc_macro2::{Ident, Literal, Span, TokenStream};
use quote::{ToTokens, quote, quote_spanned};
use syn::parse::{ParseStream, Parser};
use syn::spanned::Spanned;
use syn::{Expr, Lit, LitStr};

use crate::input::{Call, End, FieldArg, Form, Kind};
use crate::message;

/// Fields a callsite declares at most: `logweaver_marks::FIELDS_MAX`, which asserts that it is the same.
const FIELDS_MAX: usize = 32;

/// The expansion of a call of `form`, or the compile error that refuses it.
pub(crate) fn expand(input: TokenStream, form: Form) -> TokenStream {
    let parsed = (|stream: ParseStream<'_>| Call::parse(stream, form)).parse2(input);
    match parsed.and_then(|call| expand_call(call, form)) {
        Ok(tokens) => tokens,
        Err(error) => error.to_compile_error(),
    }
}

/// The expansion of an `end_span!` call, or the compile error that refuses it.
pub(crate) fn expand_end(input: TokenStream) -> TokenStream {
    let parsed = syn::parse2::<End>(input);
    match parsed.and_then(end_call) {
        Ok(tokens) => tokens,
        Err(error) => error.to_compile_error(),
    }
}

/// Sets each field of `end` by its name and ends the span while it is recorded; one that is not costs a check.
///
/// The span is a thread span or an async span: `EndSpan` takes either, and refuses anything else by name.
fn end_call(end: End) -> syn::Result<TokenStream> {
    refuse_twice(&end.fields)?;
    let krate = end.krate.into_token_stream();
    let span = Ident::new("__logweaver_span", Span::mixed_site());
    let setters = end.fields.iter().map(|field| {
        let name = field.declared_name();
        let kind = kind(field);
        let value = value(field);
        quote_spanned! {field.value.span()=>
            #krate::EndSpan::field::<#krate::kind::#kind, _>(&mut #span, #name, &#value);
        }
    });
    let mutable = (!end.fields.is_empty()).then(|| quote!(mut));
    let ended = &end.span;
    Ok(quote!({
        let #mutable #span = #ended;
        if #krate::EndSpan::is_on(&#span) {
            #(#setters)*
            #krate::EndSpan::end(#span);
        }
    }))
}

/// Refuses a field name given twice.
fn refuse_twice(fields: &[FieldArg]) -> syn::Result<()> {
    for (index, field) in fields.iter().enumerate() {
        let declared = field.declared_name();
        if fields
            .iter()
            .take(index)
            .any(|before| before.declared_name() == declared)
        {
            let name = &field.name;
            return Err(syn::Error::new(
                name.span(),
                format!("the field `{name}` is given twice"),
            ));
        }
    }
    Ok(())
}

/// The call's fields, then the message's placeholders it does not list; refused on a name given twice, a message
/// that is not a template or past [`FIELDS_MAX`] fields.
fn all_fields(mut fields: Vec<FieldArg>, message: Option<&LitStr>) -> syn::Result<Vec<FieldArg>> {
    refuse_twice(&fields)?;
    if let Some(message) = message {
        let placed = message::placeholders(&message.value())
            .map_err(|refused| syn::Error::new(message.span(), refused.describe()))?;
        for name in placed {
            if !fields.iter().any(|field| field.declared_name() == name) {
                fields.push(FieldArg::captured(Ident::new(&name, message.span())));
            }
        }
    }
    if let Some(past) = fields.get(FIELDS_MAX) {
        return Err(syn::Error::new(
            past.name.span(),
            format!(
                "a callsite has at most {FIELDS_MAX} fields (logweaver_marks::FIELDS_MAX); `{}` is one more",
                past.name
            ),
        ));
    }
    Ok(fields)
}

/// The variant of `ArgKind` and the type of `kind` a field takes: its declared kind, or `Any`.
fn kind(field: &FieldArg) -> Ident {
    let name = field.kind.map_or("Any", |kind| kind.variant());
    Ident::new(name, Span::call_site())
}

/// The setter of field number `number`: its value written by the field's kind, the error of a value that does not
/// fit at the value. A secret one is evaluated and checked against its kind, and never written.
fn setter(krate: &TokenStream, mark: &Ident, number: u8, field: &FieldArg) -> TokenStream {
    let number = Literal::u8_suffixed(number);
    let kind = kind(field);
    let value = value(field);
    if field.is_secret() {
        return quote_spanned! {field.value.span()=>
            #krate::Marker::secret::<#krate::kind::#kind, _>(&mut *#mark, &#value);
        };
    }
    quote_spanned! {field.value.span()=>
        #krate::FieldValue::<#krate::kind::#kind>::set(&#value, &mut *#mark, #number);
    }
}

/// The operand of a borrow of `field`'s value.
fn value(field: &FieldArg) -> TokenStream {
    field
        .kind
        .and_then(|kind| typed_literal(&field.value, kind))
        .unwrap_or_else(|| borrowable(&field.value))
}

/// An unsuffixed number literal typed as its field's declared kind: `4096` as `4096u64` in a `u64` field.
///
/// Without a suffix the literal would be an `i32`, which fits no `u64` field.
fn typed_literal(value: &Expr, kind: Kind) -> Option<TokenStream> {
    let Expr::Lit(syn::ExprLit { lit, .. }) = value else {
        return None;
    };
    let (digits, suffix) = match (lit, kind) {
        (Lit::Int(int), Kind::U64) if int.suffix().is_empty() => (int.base10_digits(), "u64"),
        (Lit::Int(int), Kind::I64) if int.suffix().is_empty() => (int.base10_digits(), "i64"),
        (Lit::Int(int), Kind::F64) if int.suffix().is_empty() => (int.base10_digits(), "f64"),
        (Lit::Float(float), Kind::F64) if float.suffix().is_empty() => (float.base10_digits(), "f64"),
        _ => return None,
    };
    let mut typed: Lit = syn::parse_str(&format!("{digits}{suffix}")).ok()?;
    typed.set_span(value.span());
    Some(typed.into_token_stream())
}

/// `value` as the operand of a borrow: in parentheses unless a borrow of it binds to all of it already.
///
/// `&a + b` would borrow `a` alone; `&(a)` would draw an `unused_parens` warning at the caller.
fn borrowable(value: &Expr) -> TokenStream {
    match value {
        Expr::Array(_)
        | Expr::Block(_)
        | Expr::Call(_)
        | Expr::Field(_)
        | Expr::Index(_)
        | Expr::Lit(_)
        | Expr::Macro(_)
        | Expr::MethodCall(_)
        | Expr::Paren(_)
        | Expr::Path(_)
        | Expr::Reference(_)
        | Expr::Repeat(_)
        | Expr::Struct(_)
        | Expr::Try(_)
        | Expr::Tuple(_)
        | Expr::Unary(_) => value.to_token_stream(),
        _ => quote!((#value)),
    }
}

fn expand_call(call: Call, form: Form) -> syn::Result<TokenStream> {
    let fields = all_fields(call.fields, call.message.as_ref())?;
    let krate = call.krate.into_token_stream();
    let callsite = Ident::new("__LOGWEAVER_CALLSITE", Span::mixed_site());
    let mark = Ident::new("__logweaver_mark", Span::mixed_site());
    let open = match form {
        Form::Span | Form::Async => Ident::new("span", Span::call_site()),
        Form::Log | Form::Event => Ident::new("instant", Span::call_site()),
    };
    let level = &call.level;
    let name = &call.name;
    let message = call.message.map(|message| quote!(.with_message(#message)));
    let declared = fields.iter().map(|field| {
        let name = field.declared_name();
        let kind = kind(field);
        let privacy = field.privacy.as_ref().map(|(mark, _)| {
            let variant = Ident::new(mark.variant(), Span::call_site());
            quote!(.with_privacy(#krate::Privacy::#variant))
        });
        quote!(#krate::Field::new(#name, #krate::ArgKind::#kind) #privacy)
    });
    let with_fields = (!fields.is_empty()).then(|| quote!(.with_fields(&[#(#declared),*])));
    // At most FIELDS_MAX fields, so each one's number fits a u8.
    let setters: Vec<TokenStream> = fields
        .iter()
        .zip(0..=u8::MAX)
        .filter(|(field, _)| !field.is_unset())
        .map(|(field, number)| setter(&krate, &mark, number, field))
        .collect();
    let callsite_static = quote! {
        static #callsite: #krate::Callsite = #krate::Callsite::#open(#name)
            .with_level(#krate::Level::#level)
            .at(::core::module_path!(), ::core::file!(), ::core::line!())
            #message
            #with_fields;
    };
    Ok(match (form, setters.is_empty()) {
        (Form::Span, true) => quote!({ #callsite_static #krate::#open(&#callsite) }),
        (Form::Span, false) => quote!({
            #callsite_static
            #krate::span_with(&#callsite, |#mark: &mut #krate::Marker| { #(#setters)* })
        }),
        (Form::Async, true) => quote!({ #callsite_static #krate::async_span(&#callsite) }),
        (Form::Async, false) => quote!({
            #callsite_static
            #krate::async_span_with(&#callsite, |#mark: &mut #krate::Marker| { #(#setters)* })
        }),
        (Form::Log | Form::Event, true) => quote!({ #callsite_static #krate::#open(&#callsite); }),
        (Form::Log | Form::Event, false) => quote!({
            #callsite_static
            let mut #mark = #krate::#open(&#callsite);
            if #mark.is_on() { #(#setters)* }
        }),
    })
}
