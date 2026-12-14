//! Implementation of `#[wireql::schema]`.
//!
//! The Rust items are translated to `.wql` text, which then goes through the
//! same parser, validation and code generator as a schema file. That text is
//! also what ends up in the generated `SCHEMA_SOURCE`.

use std::fmt::Write as _;

use proc_macro2::{Span, TokenStream};
use quote::quote;
use syn::ext::IdentExt;
use syn::spanned::Spanned;
use syn::{
    Attribute, Error, Expr, ExprLit, Fields, GenericArgument, Generics, Item, ItemEnum, ItemMod, ItemStruct, Lit,
    LitInt, PathArguments, PathSegment, Result, ReturnType, Type, UnOp,
};
use wireql_codegen::snake;

pub fn expand(args: TokenStream, module: ItemMod) -> Result<TokenStream> {
    if !args.is_empty() {
        return Err(Error::new(args.span(), "#[wireql::schema] takes no arguments"));
    }
    let Some((_, items)) = &module.content else {
        return Err(Error::new(
            module.ident.span(),
            "#[wireql::schema] needs the module body: `mod api { .. }`, not `mod api;`",
        ));
    };

    let mut wql = String::new();
    for item in items {
        match item {
            Item::Struct(s) => structure(&mut wql, s)?,
            Item::Enum(e) => enumeration(&mut wql, e)?,
            other => {
                return Err(Error::new(
                    other.span(),
                    "a #[wireql::schema] module may only contain `struct` and `enum` definitions",
                ))
            }
        }
    }

    let code = wireql_codegen::generate(wql.trim_end()).map_err(|e| {
        // Errors from the schema parser refer to lines of the generated text.
        let message = e.to_string();
        let message = match message.strip_prefix("line ").and_then(|rest| rest.split_once(": ")) {
            Some((_, rest)) => rest.to_string(),
            None => message,
        };
        Error::new(module.ident.span(), format!("invalid schema: {message}"))
    })?;
    let generated: TokenStream = code
        .parse()
        .map_err(|e| Error::new(module.ident.span(), format!("wireql bug: generated code does not parse: {e}")))?;

    let (attrs, vis, ident) = (&module.attrs, &module.vis, &module.ident);
    Ok(quote! {
        #(#attrs)*
        #vis mod #ident {
            #generated
        }
    })
}

fn no_generics(generics: &Generics) -> Result<()> {
    if generics.params.is_empty() {
        Ok(())
    } else {
        Err(Error::new(generics.span(), "schema types cannot be generic"))
    }
}

/// The value of `#[id(n)]`.
fn id(attrs: &[Attribute], span: Span, what: &str) -> Result<u32> {
    let mut found = None;
    for attr in attrs.iter().filter(|a| a.path().is_ident("id")) {
        if found.is_some() {
            return Err(Error::new(attr.span(), "more than one `#[id(..)]`"));
        }
        found = Some(attr.parse_args::<LitInt>()?.base10_parse::<u32>()?);
    }
    found.ok_or_else(|| {
        Error::new(span, format!("missing `#[id(n)]`: every {what} needs a stable numeric id, which is what goes on the wire"))
    })
}

/// The value of `#[default(..)]`, as `.wql` text.
fn default(attrs: &[Attribute]) -> Result<Option<String>> {
    match attrs.iter().find(|a| a.path().is_ident("default")) {
        Some(attr) => literal(&attr.parse_args::<Expr>()?).map(Some),
        None => Ok(None),
    }
}

fn literal(expr: &Expr) -> Result<String> {
    Ok(match expr {
        Expr::Lit(ExprLit { lit: Lit::Int(n), .. }) => n.base10_digits().to_string(),
        Expr::Lit(ExprLit { lit: Lit::Float(f), .. }) => f.base10_digits().to_string(),
        Expr::Lit(ExprLit { lit: Lit::Bool(b), .. }) => b.value.to_string(),
        Expr::Lit(ExprLit { lit: Lit::Str(s), .. }) => {
            let mut out = String::from('"');
            for c in s.value().chars() {
                match c {
                    '"' => out.push_str("\\\""),
                    '\\' => out.push_str("\\\\"),
                    '\n' => out.push_str("\\n"),
                    '\t' => out.push_str("\\t"),
                    c => out.push(c),
                }
            }
            out.push('"');
            out
        }
        Expr::Unary(u) if matches!(u.op, UnOp::Neg(_)) => format!("-{}", literal(&u.expr)?),
        // `None` for null, or an enum variant such as `Role::Member`.
        Expr::Path(p) if p.path.segments.last().is_some_and(|s| s.ident == "None") => "null".to_string(),
        Expr::Path(p) if !p.path.segments.is_empty() => snake(&p.path.segments.last().unwrap().ident.to_string()),
        other => {
            return Err(Error::new(
                other.span(),
                "a default must be a number, a string, `true`, `false`, `None` or an enum variant",
            ))
        }
    })
}

fn structure(out: &mut String, s: &ItemStruct) -> Result<()> {
    no_generics(&s.generics)?;
    let Fields::Named(fields) = &s.fields else {
        return Err(Error::new(s.ident.span(), "a schema struct needs named fields"));
    };
    if let Some(attr) = s.attrs.iter().find(|a| a.path().is_ident("input")) {
        attr.meta.require_path_only()?;
        return input(out, s, fields);
    }
    match s.ident.to_string().as_str() {
        "Query" => out.push_str("query {\n"),
        "Mutation" => out.push_str("mutation {\n"),
        "Subscription" => out.push_str("subscription {\n"),
        name => {
            let _ = writeln!(out, "struct {name} {{");
        }
    }
    for f in &fields.named {
        let ident = f.ident.as_ref().expect("named field");
        let _ = write!(out, "  {}: {}", id(&f.attrs, ident.span(), "field")?, ident.unraw());

        // `fn(args) -> T` is a field that takes arguments.
        let ty = match &f.ty {
            Type::BareFn(func) => {
                let mut args = Vec::new();
                for input in &func.inputs {
                    let Some((name, _)) = &input.name else {
                        return Err(Error::new(input.span(), "arguments need names: `fn(first: u32) -> ..`"));
                    };
                    let mut arg = format!(
                        "{}: {} {}",
                        id(&input.attrs, name.span(), "argument")?,
                        name.unraw(),
                        wql_type(&input.ty)?
                    );
                    if let Some(value) = default(&input.attrs)? {
                        let _ = write!(arg, " = {value}");
                    }
                    args.push(arg);
                }
                if !args.is_empty() {
                    let _ = write!(out, "({})", args.join(", "));
                }
                match &func.output {
                    ReturnType::Type(_, ty) => ty.as_ref(),
                    ReturnType::Default => {
                        return Err(Error::new(func.span(), "the field needs a type: `fn(..) -> Type`"));
                    }
                }
            }
            ty => ty,
        };
        let _ = writeln!(out, " {}", wql_type(ty)?);
    }
    out.push_str("}\n\n");
    Ok(())
}

/// `#[input] struct NewPost { .. }`: a struct-shaped argument value.
fn input(out: &mut String, s: &ItemStruct, fields: &syn::FieldsNamed) -> Result<()> {
    let _ = writeln!(out, "input {} {{", s.ident);
    for f in &fields.named {
        let ident = f.ident.as_ref().expect("named field");
        if matches!(f.ty, Type::BareFn(_)) {
            return Err(Error::new(f.ty.span(), "an input field cannot take arguments"));
        }
        let _ = write!(out, "  {}: {} {}", id(&f.attrs, ident.span(), "field")?, ident.unraw(), wql_type(&f.ty)?);
        if let Some(value) = default(&f.attrs)? {
            let _ = write!(out, " = {value}");
        }
        out.push('\n');
    }
    out.push_str("}\n\n");
    Ok(())
}

fn enumeration(out: &mut String, e: &ItemEnum) -> Result<()> {
    no_generics(&e.generics)?;
    let name = &e.ident;
    if e.variants.is_empty() {
        return Err(Error::new(name.span(), "a schema enum needs at least one variant"));
    }

    // Unit variants: a schema enum.
    if e.variants.iter().all(|v| matches!(v.fields, Fields::Unit)) {
        let _ = writeln!(out, "enum {name} {{");
        for v in &e.variants {
            let _ = writeln!(out, "  {}: {}", id(&v.attrs, v.ident.span(), "variant")?, snake(&v.ident.to_string()));
        }
        out.push_str("}\n\n");
        return Ok(());
    }

    // One struct per variant: a schema union.
    let _ = writeln!(out, "union {name} {{");
    for v in &e.variants {
        let ty = match &v.fields {
            Fields::Unnamed(f) if f.unnamed.len() == 1 => &f.unnamed[0].ty,
            _ => {
                return Err(Error::new(
                    v.span(),
                    "an enum must have only unit variants (a schema enum) or only variants holding one struct, like `User(User)` (a schema union)",
                ))
            }
        };
        let target = wql_type(ty)?;
        if v.ident != target {
            return Err(Error::new(
                v.ident.span(),
                format!("a union variant is named after the struct it holds: `{target}({target})`"),
            ));
        }
        let _ = writeln!(out, "  {}: {target}", id(&v.attrs, v.ident.span(), "variant")?);
    }
    out.push_str("}\n\n");
    Ok(())
}

/// The single type argument of `Option<T>` or `Vec<T>`.
fn type_argument(seg: &PathSegment) -> Result<&Type> {
    if let PathArguments::AngleBracketed(args) = &seg.arguments {
        if let (1, Some(GenericArgument::Type(ty))) = (args.args.len(), args.args.first()) {
            return Ok(ty);
        }
    }
    Err(Error::new(seg.span(), format!("`{}` needs exactly one type argument", seg.ident)))
}

/// Translate a Rust type to its `.wql` spelling.
fn wql_type(ty: &Type) -> Result<String> {
    const HELP: &str = "supported types: bool, i32, i64, u32, u64, f32, f64, String, Vec<u8>, Option<T>, Vec<T> and the schema's own structs and enums";
    let seg = match ty {
        Type::Path(p) if p.qself.is_none() && !p.path.segments.is_empty() => p.path.segments.last().unwrap(),
        other => return Err(Error::new(other.span(), format!("unsupported type; {HELP}"))),
    };
    let name = seg.ident.to_string();
    let plain = matches!(seg.arguments, PathArguments::None);
    Ok(match name.as_str() {
        "Option" => {
            let inner = wql_type(type_argument(seg)?)?;
            if inner.ends_with('?') {
                return Err(Error::new(ty.span(), "`Option<Option<..>>` has no schema equivalent"));
            }
            format!("{inner}?")
        }
        "Vec" => {
            let inner = type_argument(seg)?;
            if matches!(inner, Type::Path(p) if p.path.is_ident("u8")) {
                "bytes".to_string()
            } else {
                format!("[{}]", wql_type(inner)?)
            }
        }
        "String" if plain => "string".to_string(),
        "bool" | "i32" | "i64" | "u32" | "u64" | "f32" | "f64" if plain => name,
        "u8" | "u16" | "u128" | "usize" | "i8" | "i16" | "i128" | "isize" | "char" | "str" => {
            return Err(Error::new(ty.span(), format!("`{name}` is not a schema type; {HELP}")));
        }
        _ if plain => name,
        _ => return Err(Error::new(ty.span(), format!("unsupported generic type; {HELP}"))),
    })
}
