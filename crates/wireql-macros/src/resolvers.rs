//! Implementation of `#[wireql::resolvers]`.
//!
//! The impl block is kept as written. Each `async fn` in it additionally
//! becomes the resolver of the schema field with the same name.

use proc_macro2::TokenStream as TokenStream2;
use quote::{quote, quote_spanned};
use syn::ext::IdentExt;
use syn::parse::Parser;
use syn::spanned::Spanned;
use syn::{Error, FnArg, ImplItem, ItemImpl, Pat, Path, Result, ReturnType, Type};

pub fn expand(args: TokenStream2, block: ItemImpl) -> Result<TokenStream2> {
    let mut on: Option<Path> = None;
    let mut ctx: Option<Type> = None;
    let parser = syn::meta::parser(|meta| {
        if meta.path.is_ident("on") {
            on = Some(meta.value()?.parse()?);
        } else if meta.path.is_ident("ctx") {
            ctx = Some(meta.value()?.parse()?);
        } else {
            return Err(meta.error("unknown option; expected `on = <schema struct>` or `ctx = <context type>`"));
        }
        Ok(())
    });
    const USAGE: &str = "expected `#[wireql::resolvers(on = <schema struct>, ctx = <context type>)]`";
    let span = args.span();
    parser.parse2(args)?;
    let on = on.ok_or_else(|| Error::new(span, format!("missing `on`; {USAGE}")))?;
    let ctx = ctx.ok_or_else(|| Error::new(span, format!("missing `ctx`; {USAGE}")))?;

    if let Some((_, path, _)) = &block.trait_ {
        return Err(Error::new(path.span(), "#[wireql::resolvers] goes on an inherent impl: `impl MyType { .. }`"));
    }
    if !block.generics.params.is_empty() {
        return Err(Error::new(block.generics.span(), "#[wireql::resolvers] does not support generic impls"));
    }
    let self_ty = &block.self_ty;

    let mut impls = Vec::new();
    for item in &block.items {
        let ImplItem::Fn(method) = item else { continue };
        let sig = &method.sig;
        let name = &sig.ident;
        if sig.asyncness.is_none() {
            return Err(Error::new(sig.fn_token.span(), "a resolver must be an `async fn`; move helper functions to another impl block"));
        }
        if !sig.generics.params.is_empty() {
            return Err(Error::new(sig.generics.span(), "a resolver cannot be generic"));
        }
        let output = match &sig.output {
            ReturnType::Type(_, ty) => ty,
            ReturnType::Default => {
                return Err(Error::new(sig.span(), "a resolver returns `Result<T, String>`, where `T` is the field's type"))
            }
        };

        let mut inputs = sig.inputs.iter();
        match inputs.next() {
            Some(FnArg::Receiver(r)) if r.reference.is_some() && r.mutability.is_none() => {}
            _ => return Err(Error::new(sig.inputs.span(), "a resolver takes `&self` first: the value the field is read from")),
        }
        // A reference parameter is the context; schema arguments are owned
        // values, matched to the schema by name.
        let mut call = Vec::new();
        let mut has_ctx = false;
        for input in inputs {
            let FnArg::Typed(arg) = input else { unreachable!("a second receiver does not parse") };
            if matches!(&*arg.ty, Type::Reference(_)) {
                if has_ctx {
                    return Err(Error::new(arg.span(), "only one reference parameter is allowed: the context"));
                }
                has_ctx = true;
                call.push(quote_spanned!(arg.ty.span()=> __ctx));
                continue;
            }
            let Pat::Ident(pat) = &*arg.pat else {
                return Err(Error::new(arg.pat.span(), "name the argument after the schema argument, for example `first: u32`"));
            };
            let arg_name = &pat.ident;
            call.push(quote_spanned!(arg_name.span()=> __args.#arg_name));
        }

        let hash = wireql_codegen::field_hash(&name.unraw().to_string());
        // Spanned to the method name: an unknown field is reported there.
        let header = crate::respan(quote!(::wireql::ResolveField<#on, #ctx, #hash>), name.span());
        // Spanned to the return type: that is where a wrong type is reported.
        let body = crate::respan(quote!(<#self_ty>::#name(self, #(#call),*).await), output.span());
        let named = crate::respan(quote!(__wireql_named::<#on, #hash>), name.span());
        impls.push(quote! {
            const _: fn() = {
                fn __wireql_named<S: ::wireql::NamedField<N>, const N: u64>() {}
                #named
            };

            #[automatically_derived]
            impl #header for #self_ty {
                #[allow(unused_variables)]
                fn resolve(
                    &self,
                    __ctx: &#ctx,
                    __args: <#on as ::wireql::FieldSpec<#ctx, #hash>>::Args,
                ) -> impl ::std::future::Future<
                    Output = ::std::result::Result<<#on as ::wireql::FieldSpec<#ctx, #hash>>::Out, ::std::string::String>,
                > + ::std::marker::Send {
                    async move {
                        let __out: ::std::result::Result<<#on as ::wireql::FieldSpec<#ctx, #hash>>::Out, ::std::string::String> = #body;
                        __out
                    }
                }
            }
        });
    }

    Ok(quote! {
        #block
        #(#impls)*
    })
}
