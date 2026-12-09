//! Implementation of `#[derive(Select)]`.

use proc_macro2::TokenStream as TokenStream2;
use quote::{format_ident, quote, quote_spanned};
use syn::ext::IdentExt;
use syn::spanned::Spanned;
use syn::{Data, DeriveInput, Error, Expr, Fields, Ident, Path, Result};

/// Options from `#[wireql(..)]` on one field.
#[derive(Default)]
struct FieldOptions {
    /// Schema field name, when it differs from the Rust field name.
    field: Option<Ident>,
    /// Optional arguments: `args(first = 2)` becomes `.first(2)`.
    args: Vec<(Ident, Expr)>,
    /// A complete selector expression, replacing the automatic one.
    with: Option<Expr>,
}

pub fn expand(input: DeriveInput) -> Result<TokenStream2> {
    let name = &input.ident;
    if !input.generics.params.is_empty() {
        return Err(Error::new(input.generics.span(), "#[derive(Select)] does not support generic structs"));
    }

    let mut on: Option<Path> = None;
    for attr in input.attrs.iter().filter(|a| a.path().is_ident("wireql")) {
        attr.parse_nested_meta(|meta| {
            if meta.path.is_ident("on") {
                on = Some(meta.value()?.parse()?);
                Ok(())
            } else {
                Err(meta.error("unknown option; expected `on = <schema struct>`"))
            }
        })?;
    }
    let on = on.ok_or_else(|| {
        Error::new(name.span(), "missing `#[wireql(on = <schema struct>)]`, for example `#[wireql(on = schema::User)]`")
    })?;

    let fields = match &input.data {
        Data::Struct(data) => match &data.fields {
            Fields::Named(named) => &named.named,
            _ => return Err(Error::new(name.span(), "#[derive(Select)] needs a struct with named fields")),
        },
        _ => return Err(Error::new(name.span(), "#[derive(Select)] only works on structs")),
    };
    if fields.is_empty() {
        return Err(Error::new(name.span(), "#[derive(Select)] needs at least one field"));
    }

    let mut idents = Vec::new();
    let mut selectors = Vec::new();
    for f in fields {
        let ident = f.ident.as_ref().expect("named field");
        let ty = &f.ty;

        let mut options = FieldOptions::default();
        for attr in f.attrs.iter().filter(|a| a.path().is_ident("wireql")) {
            attr.parse_nested_meta(|meta| {
                if meta.path.is_ident("field") {
                    options.field = Some(meta.value()?.call(Ident::parse_any)?);
                } else if meta.path.is_ident("with") {
                    options.with = Some(meta.value()?.parse()?);
                } else if meta.path.is_ident("args") {
                    meta.parse_nested_meta(|arg| {
                        let arg_name = arg.path.get_ident().cloned().ok_or_else(|| arg.error("expected an argument name"))?;
                        options.args.push((arg_name, arg.value()?.parse()?));
                        Ok(())
                    })?;
                } else {
                    return Err(meta.error("unknown option; expected `field = ..`, `args(..)` or `with = ..`"));
                }
                Ok(())
            })?;
        }

        let selector = match options.with {
            Some(expr) => {
                if options.field.is_some() || !options.args.is_empty() {
                    return Err(Error::new(expr.span(), "`with` replaces the whole selector; remove `field` and `args`"));
                }
                quote_spanned!(expr.span()=> (#expr))
            }
            None => {
                // The generated schema struct has one hidden function per
                // field, generic over the Rust type the field is decoded as.
                // A wrong name or type fails to compile right here.
                let schema_field = options.field.unwrap_or_else(|| ident.clone());
                let hook = format_ident!("__{}", schema_field.unraw(), span = schema_field.span());
                let setters = options.args.iter().map(|(arg, value)| quote_spanned!(arg.span()=> .#arg(#value)));
                quote_spanned!(ty.span()=> <#on>::#hook::<#ty>() #(#setters)*)
            }
        };
        idents.push(ident);
        selectors.push(selector);
    }

    Ok(quote! {
        #[automatically_derived]
        impl ::wireql::Select<#on> for #name {
            fn push_fields(out: &mut ::std::vec::Vec<::wireql::FieldSel>) {
                #( ::wireql::FieldSet::<#on>::push(&#selectors, out); )*
            }

            fn extract_fields(
                it: &mut ::std::vec::IntoIter<::wireql::Value>,
            ) -> ::std::result::Result<Self, ::wireql::Error> {
                ::std::result::Result::Ok(#name {
                    #( #idents: ::wireql::FieldSet::<#on>::extract(&#selectors, it)?, )*
                })
            }
        }
    })
}
