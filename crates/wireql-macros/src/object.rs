//! Implementation of `#[derive(Object)]`.
//!
//! Every member of the struct becomes the resolver of the schema field with
//! the same name: the generated impl returns a clone of the member.

use proc_macro2::TokenStream as TokenStream2;
use quote::{quote, quote_spanned};
use syn::ext::IdentExt;
use syn::spanned::Spanned;
use syn::{Data, DeriveInput, Error, Fields, Ident, Path, Result};

pub fn expand(input: DeriveInput) -> Result<TokenStream2> {
    let name = &input.ident;
    if !input.generics.params.is_empty() {
        return Err(Error::new(input.generics.span(), "#[derive(Object)] does not support generic structs"));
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
            _ => return Err(Error::new(name.span(), "#[derive(Object)] needs a struct with named fields")),
        },
        _ => return Err(Error::new(name.span(), "#[derive(Object)] only works on structs")),
    };

    let mut impls = Vec::new();
    for f in fields {
        let ident = f.ident.as_ref().expect("named field");
        let ty = &f.ty;

        let mut schema_field: Option<Ident> = None;
        let mut skip = false;
        for attr in f.attrs.iter().filter(|a| a.path().is_ident("wireql")) {
            attr.parse_nested_meta(|meta| {
                if meta.path.is_ident("field") {
                    schema_field = Some(meta.value()?.call(Ident::parse_any)?);
                } else if meta.path.is_ident("skip") {
                    skip = true;
                } else {
                    return Err(meta.error("unknown option; expected `field = ..` or `skip`"));
                }
                Ok(())
            })?;
        }
        if skip {
            if let Some(field) = schema_field {
                return Err(Error::new(field.span(), "`skip` and `field` cannot be combined"));
            }
            continue;
        }

        let schema_field = schema_field.unwrap_or_else(|| ident.clone());
        let hash = wireql_codegen::field_hash(&schema_field.unraw().to_string());
        // A name the schema struct does not have fails here.
        let named = crate::respan(quote!(__wireql_named::<#on, #hash>), schema_field.span());
        // A leaf member of the wrong type fails here, with a clear message.
        let plain = quote_spanned!(ty.span()=> __wireql_plain::<#on, #ty, #hash>);
        impls.push(quote! {
            const _: () = {
                fn __wireql_named<S: ::wireql::NamedField<N>, const N: u64>() {}
                fn __wireql_plain<S: ::wireql::PlainAs<T, N>, T, const N: u64>() {}
                const _: fn() = #named;
                const _: fn() = #plain;

                #[automatically_derived]
                impl<C> ::wireql::ResolveField<#on, C, #hash> for #name
                where
                    #on: ::wireql::FieldSpec<C, #hash, Out = #ty>,
                {
                    fn resolve(
                        &self,
                        _: &C,
                        _: <#on as ::wireql::FieldSpec<C, #hash>>::Args,
                    ) -> impl ::std::future::Future<
                        Output = ::std::result::Result<<#on as ::wireql::FieldSpec<C, #hash>>::Out, ::std::string::String>,
                    > + ::std::marker::Send {
                        ::std::future::ready(::std::result::Result::Ok(::std::clone::Clone::clone(&self.#ident)))
                    }
                }
            };
        });
    }

    Ok(quote! { #(#impls)* })
}
