//! Lexer, parser and resolver for `.wql` text.
//!
//! Every error carries the byte range it is about. [`parse`] turns that
//! into the `line N: ..` text build scripts print; [`analyze`] keeps the
//! range, and an outline of the declarations, for editors.

use std::collections::{HashMap, HashSet};

use crate::{
    Arg, Enum, Error, Field, Input, Kind, Literal, Result, Scalar, Schema, Struct, Type, Union, MUTATION_ROOT,
    QUERY_ROOT, SUBSCRIPTION_ROOT,
};

// ---------------------------------------------------------------- positions

/// A range of the source text, in bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Span {
    pub start: usize,
    pub end: usize,
}

impl Span {
    pub fn contains(&self, offset: usize) -> bool {
        self.start <= offset && offset <= self.end
    }

    fn to(self, end: Span) -> Span {
        Span { start: self.start, end: end.end }
    }
}

/// A schema error and where it is.
#[derive(Debug, Clone, PartialEq)]
pub struct Diagnostic {
    pub message: String,
    pub span: Span,
}

type Parsed<T> = std::result::Result<T, Diagnostic>;

macro_rules! fail {
    ($span:expr, $($t:tt)*) => {
        return ::std::result::Result::Err(Diagnostic { message: format!($($t)*), span: $span })
    };
}

/// The 1-based line of a byte offset.
pub fn line_of(src: &str, offset: usize) -> usize {
    src.as_bytes()[..offset.min(src.len())].iter().filter(|b| **b == b'\n').count() + 1
}

// ---------------------------------------------------------------- lexer

#[derive(Debug, Clone, PartialEq)]
pub enum Tok {
    Ident(String),
    Num(String),
    Str(String),
    /// One of `{ } ( ) [ ] : , ? =`.
    P(char),
    Eof,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Token {
    pub tok: Tok,
    pub span: Span,
}

/// Split source text into tokens. Comments and whitespace are dropped. On
/// an error, the tokens before it are returned alongside.
pub fn lex(src: &str) -> (Vec<Token>, Option<Diagnostic>) {
    let mut out = Vec::new();
    let error = lex_into(src, &mut out).err();
    (out, error)
}

fn lex_into(src: &str, out: &mut Vec<Token>) -> Parsed<()> {
    // Characters with their byte offsets.
    let cs: Vec<(usize, char)> = src.char_indices().collect();
    let at = |i: usize| cs.get(i).map_or(src.len(), |(offset, _)| *offset);
    let ch = |i: usize| cs.get(i).map(|(_, c)| *c);
    let span = |from: usize, to: usize| Span { start: at(from), end: at(to) };
    let mut i = 0;
    while let Some(c) = ch(i) {
        let start = i;
        if c.is_whitespace() {
            i += 1;
        } else if c == '/' && ch(i + 1) == Some('/') {
            while ch(i).is_some_and(|c| c != '\n') {
                i += 1;
            }
        } else if c.is_ascii_alphabetic() || c == '_' {
            while ch(i).is_some_and(|c| c.is_ascii_alphanumeric() || c == '_') {
                i += 1;
            }
            out.push(Token { tok: Tok::Ident(src[at(start)..at(i)].to_string()), span: span(start, i) });
        } else if c.is_ascii_digit() || (c == '-' && ch(i + 1).is_some_and(|n| n.is_ascii_digit())) {
            i += 1;
            while ch(i).is_some_and(|c| c.is_ascii_digit() || c == '.') {
                i += 1;
            }
            out.push(Token { tok: Tok::Num(src[at(start)..at(i)].to_string()), span: span(start, i) });
        } else if c == '"' {
            i += 1;
            let mut s = String::new();
            loop {
                match ch(i) {
                    None | Some('\n') => fail!(span(start, i), "unterminated string"),
                    Some('"') => break,
                    Some('\\') => {
                        i += 1;
                        match ch(i) {
                            Some('n') => s.push('\n'),
                            Some('t') => s.push('\t'),
                            Some('"') => s.push('"'),
                            Some('\\') => s.push('\\'),
                            _ => fail!(span(i - 1, i + 1), "unknown string escape"),
                        }
                    }
                    Some(c) => s.push(c),
                }
                i += 1;
            }
            i += 1;
            out.push(Token { tok: Tok::Str(s), span: span(start, i) });
        } else if "{}()[]:,?=".contains(c) {
            i += 1;
            out.push(Token { tok: Tok::P(c), span: span(start, i) });
        } else {
            fail!(span(start, i + 1), "unexpected character {c:?}");
        }
    }
    Ok(())
}

// ---------------------------------------------------------------- raw syntax tree

struct RawType {
    kind: RawKind,
    nullable: bool,
    span: Span,
}

enum RawKind {
    Name(String),
    List(Box<RawType>),
}

struct RawArg {
    id: u32,
    name: String,
    ty: RawType,
    default: Option<Token>,
    /// The name.
    span: Span,
}

struct RawField {
    id: u32,
    name: String,
    args: Vec<RawArg>,
    ty: RawType,
    /// The name.
    span: Span,
}

/// `id: name` inside an enum or a union.
struct RawName {
    id: u32,
    name: String,
    span: Span,
}

enum ItemBody {
    Struct(Vec<RawField>),
    Enum(Vec<RawName>),
    Union(Vec<RawName>),
    Input(Vec<RawArg>),
}

struct Item {
    name: String,
    /// The name; for `query` and `mutation`, the keyword.
    name_span: Span,
    /// From the keyword to the closing brace.
    span: Span,
    kind: DeclKind,
    body: ItemBody,
}

struct Parser {
    toks: Vec<Token>,
    pos: usize,
    items: Vec<Item>,
}

impl Parser {
    fn peek(&self) -> &Tok {
        &self.toks[self.pos].tok
    }

    fn span(&self) -> Span {
        self.toks[self.pos].span
    }

    /// The span of the token before the current one.
    fn last(&self) -> Span {
        self.toks[self.pos.saturating_sub(1)].span
    }

    fn next(&mut self) -> Token {
        let t = self.toks[self.pos].clone();
        if self.pos + 1 < self.toks.len() {
            self.pos += 1;
        }
        t
    }

    fn eat(&mut self, c: char) -> bool {
        if *self.peek() == Tok::P(c) {
            self.next();
            true
        } else {
            false
        }
    }

    fn expect(&mut self, c: char) -> Parsed<()> {
        if !self.eat(c) {
            fail!(self.span(), "expected `{c}`, found {}", describe(self.peek()));
        }
        Ok(())
    }

    fn ident(&mut self) -> Parsed<(String, Span)> {
        let t = self.next();
        match t.tok {
            Tok::Ident(s) => Ok((s, t.span)),
            other => fail!(t.span, "expected a name, found {}", describe(&other)),
        }
    }

    fn id(&mut self) -> Parsed<u32> {
        let t = self.next();
        match t.tok {
            Tok::Num(s) => match s.parse::<u32>() {
                Ok(n) if n >= 1 => Ok(n),
                _ => fail!(t.span, "ids must be whole numbers from 1 upward, found `{s}`"),
            },
            other => fail!(t.span, "expected a numeric id, found {}", describe(&other)),
        }
    }

    /// Parse every item into `self.items`. Items before an error are kept.
    fn items(&mut self) -> Parsed<()> {
        while *self.peek() != Tok::Eof {
            let (kw, kw_span) = self.ident()?;
            let (kind, name, name_span) = match kw.as_str() {
                "query" => (DeclKind::Query, QUERY_ROOT.to_string(), kw_span),
                "mutation" => (DeclKind::Mutation, MUTATION_ROOT.to_string(), kw_span),
                "subscription" => (DeclKind::Subscription, SUBSCRIPTION_ROOT.to_string(), kw_span),
                "struct" | "enum" | "union" | "input" => {
                    let (name, span) = self.ident()?;
                    let kind = match kw.as_str() {
                        "struct" => DeclKind::Struct,
                        "enum" => DeclKind::Enum,
                        "union" => DeclKind::Union,
                        _ => DeclKind::Input,
                    };
                    if kind == DeclKind::Struct && is_root_name(&name) {
                        fail!(span, "`{name}` is reserved; use a `{} {{ }}` block", name.to_lowercase());
                    }
                    (kind, name, span)
                }
                other => {
                    fail!(kw_span, "expected `struct`, `enum`, `union`, `input`, `query`, `mutation` or `subscription`, found `{other}`")
                }
            };
            let body = match kind {
                DeclKind::Struct | DeclKind::Query | DeclKind::Mutation | DeclKind::Subscription => {
                    ItemBody::Struct(self.fields()?)
                }
                DeclKind::Enum => ItemBody::Enum(self.numbered_names()?),
                DeclKind::Union => ItemBody::Union(self.numbered_names()?),
                DeclKind::Input => {
                    self.expect('{')?;
                    let mut fields = Vec::new();
                    while !self.eat('}') {
                        fields.push(self.arg()?);
                    }
                    ItemBody::Input(fields)
                }
            };
            self.items.push(Item { name, name_span, span: kw_span.to(self.last()), kind, body });
        }
        Ok(())
    }

    fn numbered_names(&mut self) -> Parsed<Vec<RawName>> {
        self.expect('{')?;
        let mut out = Vec::new();
        while !self.eat('}') {
            let id = self.id()?;
            self.expect(':')?;
            let (name, span) = self.ident()?;
            out.push(RawName { id, name, span });
            self.eat(',');
        }
        Ok(out)
    }

    fn fields(&mut self) -> Parsed<Vec<RawField>> {
        self.expect('{')?;
        let mut out = Vec::new();
        while !self.eat('}') {
            let id = self.id()?;
            self.expect(':')?;
            let (name, span) = self.ident()?;
            let mut args = Vec::new();
            if self.eat('(') {
                while !self.eat(')') {
                    args.push(self.arg()?);
                }
            }
            let ty = self.ty()?;
            self.eat(',');
            out.push(RawField { id, name, args, ty, span });
        }
        Ok(out)
    }

    /// `1: name type = default`, as an argument or an input field.
    fn arg(&mut self) -> Parsed<RawArg> {
        let id = self.id()?;
        self.expect(':')?;
        let (name, span) = self.ident()?;
        let ty = self.ty()?;
        let default = if self.eat('=') { Some(self.next()) } else { None };
        self.eat(',');
        Ok(RawArg { id, name, ty, default, span })
    }

    fn ty(&mut self) -> Parsed<RawType> {
        let start = self.span();
        let kind = if self.eat('[') {
            let inner = self.ty()?;
            self.expect(']')?;
            RawKind::List(Box::new(inner))
        } else {
            RawKind::Name(self.ident()?.0)
        };
        let span = start.to(self.last());
        let nullable = self.eat('?');
        Ok(RawType { kind, nullable, span })
    }
}

fn is_root_name(name: &str) -> bool {
    name == QUERY_ROOT || name == MUTATION_ROOT || name == SUBSCRIPTION_ROOT
}

fn describe(t: &Tok) -> String {
    match t {
        Tok::Ident(s) | Tok::Num(s) => format!("`{s}`"),
        Tok::Str(s) => format!("{s:?}"),
        Tok::P(c) => format!("`{c}`"),
        Tok::Eof => "end of file".into(),
    }
}

// ---------------------------------------------------------------- outline

/// What a declaration is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeclKind {
    Struct,
    Enum,
    Union,
    Input,
    Query,
    Mutation,
    Subscription,
}

/// One top-level item of a schema file.
#[derive(Debug, Clone, PartialEq)]
pub struct Decl {
    pub kind: DeclKind,
    /// `Query`, `Mutation` and `Subscription` for the root blocks.
    pub name: String,
    /// The name; for the root blocks, the keyword.
    pub name_span: Span,
    /// The whole item, keyword to closing brace.
    pub span: Span,
}

/// A place where a type is named: a field or argument type, or a union variant.
#[derive(Debug, Clone, PartialEq)]
pub struct TypeRef {
    pub name: String,
    pub span: Span,
}

/// The declarations of a file and the references between them. Covers the
/// items that parsed, also when a later item has an error.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Outline {
    pub decls: Vec<Decl>,
    pub refs: Vec<TypeRef>,
}

/// Everything an editor wants to know about a schema file.
#[derive(Debug, Clone, PartialEq)]
pub struct Analysis {
    /// The schema, when the file is valid.
    pub schema: Option<Schema>,
    /// The first error, when it is not.
    pub error: Option<Diagnostic>,
    pub outline: Outline,
}

fn type_refs(ty: &RawType, out: &mut Vec<TypeRef>) {
    match &ty.kind {
        RawKind::Name(name) => out.push(TypeRef { name: name.clone(), span: ty.span }),
        RawKind::List(inner) => type_refs(inner, out),
    }
}

fn outline(items: &[Item]) -> Outline {
    let mut o = Outline::default();
    for item in items {
        o.decls.push(Decl { kind: item.kind, name: item.name.clone(), name_span: item.name_span, span: item.span });
        match &item.body {
            ItemBody::Struct(fields) => {
                for f in fields {
                    f.args.iter().for_each(|a| type_refs(&a.ty, &mut o.refs));
                    type_refs(&f.ty, &mut o.refs);
                }
            }
            ItemBody::Input(fields) => fields.iter().for_each(|a| type_refs(&a.ty, &mut o.refs)),
            ItemBody::Union(variants) => {
                o.refs.extend(variants.iter().map(|v| TypeRef { name: v.name.clone(), span: v.span }));
            }
            ItemBody::Enum(_) => {}
        }
    }
    o
}

// ---------------------------------------------------------------- resolving

#[derive(Clone, Copy)]
enum Named {
    Struct(usize),
    Enum(usize),
    Union(usize),
    Input(usize),
}

struct Resolver<'a> {
    names: HashMap<String, Named>,
    schema: &'a Schema,
}

impl Resolver<'_> {
    fn ty(&self, raw: &RawType) -> Parsed<Type> {
        let kind = match &raw.kind {
            RawKind::List(inner) => Kind::List(Box::new(self.ty(inner)?)),
            RawKind::Name(name) => {
                if let Some(s) = Scalar::from_name(name) {
                    Kind::Scalar(s)
                } else {
                    match self.names.get(name) {
                        Some(Named::Struct(i)) => {
                            if is_root_name(name) {
                                fail!(raw.span, "`{name}` cannot be used as a field type");
                            }
                            Kind::Struct(*i)
                        }
                        Some(Named::Enum(i)) => Kind::Enum(*i),
                        Some(Named::Union(i)) => Kind::Union(*i),
                        Some(Named::Input(i)) => Kind::Input(*i),
                        None => fail!(raw.span, "unknown type `{name}`"),
                    }
                }
            }
        };
        Ok(Type { kind, nullable: raw.nullable })
    }

    /// Resolve an argument or an input field.
    fn arg(&self, ra: &RawArg, what: &str) -> Parsed<Arg> {
        let ty = self.ty(&ra.ty)?;
        if !ty.is_input() {
            fail!(ra.ty.span, "{what} `{}` must be a scalar, an enum, an input or a list of those", ra.name);
        }
        let default = match &ra.default {
            Some(tok) => Some(self.literal(tok, &ty)?),
            None => None,
        };
        Ok(Arg { id: ra.id, name: ra.name.clone(), ty, default })
    }

    fn literal(&self, token: &Token, ty: &Type) -> Parsed<Literal> {
        let (tok, span) = (&token.tok, token.span);
        let mismatch =
            || Diagnostic { message: format!("default {} does not fit the argument type", describe(tok)), span };
        if *tok == Tok::Ident("null".into()) {
            if !ty.nullable {
                fail!(span, "default `null` on a non-nullable argument");
            }
            return Ok(Literal::Null);
        }
        Ok(match (&ty.kind, tok) {
            (Kind::Scalar(Scalar::Bool), Tok::Ident(s)) if s == "true" => Literal::Bool(true),
            (Kind::Scalar(Scalar::Bool), Tok::Ident(s)) if s == "false" => Literal::Bool(false),
            (Kind::Scalar(Scalar::I32), Tok::Num(s)) => Literal::Int(s.parse::<i32>().map_err(|_| mismatch())? as i64),
            (Kind::Scalar(Scalar::I64), Tok::Num(s)) => Literal::Int(s.parse().map_err(|_| mismatch())?),
            (Kind::Scalar(Scalar::U32), Tok::Num(s)) => {
                Literal::UInt(s.parse::<u32>().map_err(|_| mismatch())? as u64)
            }
            (Kind::Scalar(Scalar::U64), Tok::Num(s)) => Literal::UInt(s.parse().map_err(|_| mismatch())?),
            (Kind::Scalar(Scalar::F32 | Scalar::F64), Tok::Num(s)) => {
                Literal::Float(s.parse().map_err(|_| mismatch())?)
            }
            (Kind::Scalar(Scalar::String), Tok::Str(s)) => Literal::Str(s.clone()),
            (Kind::Enum(e), Tok::Ident(s)) => {
                let def = &self.schema.enums[*e];
                match def.values.iter().find(|(_, n)| n == s) {
                    Some((id, _)) => Literal::Enum(*id),
                    None => fail!(span, "enum `{}` has no value `{s}`", def.name),
                }
            }
            (Kind::Scalar(Scalar::Bytes) | Kind::List(_), _) => {
                fail!(span, "defaults are not supported for bytes and list arguments")
            }
            (Kind::Input(_), _) => fail!(span, "defaults are not supported for input-typed values"),
            _ => return Err(mismatch()),
        })
    }
}

/// Ids and names must be unique. The error points at the second use.
fn unique<'a>(what: &str, owner: &str, items: impl Iterator<Item = (u32, &'a str, Span)>) -> Parsed<()> {
    let mut ids = HashSet::new();
    let mut names = HashSet::new();
    for (id, name, span) in items {
        if !ids.insert(id) {
            fail!(span, "{what} id {id} is used twice in `{owner}`");
        }
        if !names.insert(name) {
            fail!(span, "{what} `{name}` is declared twice in `{owner}`");
        }
    }
    Ok(())
}

fn resolve(items: &[Item]) -> Parsed<Schema> {
    // Pass 1: register every type name, so types can refer to each other in any order.
    let mut schema = Schema::default();
    let mut names: HashMap<String, Named> = HashMap::new();
    for item in items {
        let name = &item.name;
        let named = match &item.body {
            ItemBody::Struct(_) => {
                schema.structs.push(Struct { name: name.clone(), fields: Vec::new() });
                Named::Struct(schema.structs.len() - 1)
            }
            ItemBody::Enum(values) => {
                unique("value", name, values.iter().map(|v| (v.id, v.name.as_str(), v.span)))?;
                let values = values.iter().map(|v| (v.id, v.name.clone())).collect();
                schema.enums.push(Enum { name: name.clone(), values });
                Named::Enum(schema.enums.len() - 1)
            }
            ItemBody::Union(_) => {
                schema.unions.push(Union { name: name.clone(), variants: Vec::new() });
                Named::Union(schema.unions.len() - 1)
            }
            ItemBody::Input(_) => {
                schema.inputs.push(Input { name: name.clone(), fields: Vec::new() });
                Named::Input(schema.inputs.len() - 1)
            }
        };
        if Scalar::from_name(name).is_some() {
            fail!(item.name_span, "`{name}` is a built-in scalar name");
        }
        if names.insert(name.clone(), named).is_some() {
            fail!(item.name_span, "`{name}` is declared twice");
        }
    }

    // Pass 2: resolve fields, arguments and union variants.
    let mut structs: Vec<Vec<Field>> = Vec::new();
    let mut unions: Vec<Vec<(u32, usize)>> = Vec::new();
    let mut inputs: Vec<(Vec<Arg>, Span)> = Vec::new();
    {
        let resolver = Resolver { names, schema: &schema };
        for item in items {
            let name = &item.name;
            match &item.body {
                ItemBody::Struct(raw_fields) => {
                    unique("field", name, raw_fields.iter().map(|f| (f.id, f.name.as_str(), f.span)))?;
                    let mut fields = Vec::new();
                    for rf in raw_fields {
                        let owner = format!("{name}.{}", rf.name);
                        unique("argument", &owner, rf.args.iter().map(|a| (a.id, a.name.as_str(), a.span)))?;
                        let args = rf.args.iter().map(|ra| resolver.arg(ra, "argument")).collect::<Parsed<Vec<_>>>()?;
                        let ty = resolver.ty(&rf.ty)?;
                        if let Kind::Input(i) = ty.base() {
                            fail!(
                                rf.ty.span,
                                "input `{}` can only be used as an argument type, not as the type of `{owner}`",
                                schema.inputs[*i].name
                            );
                        }
                        fields.push(Field { id: rf.id, name: rf.name.clone(), args, ty });
                    }
                    structs.push(fields);
                }
                ItemBody::Union(raw_variants) => {
                    unique("variant", name, raw_variants.iter().map(|v| (v.id, v.name.as_str(), v.span)))?;
                    let mut variants = Vec::new();
                    for v in raw_variants {
                        match resolver.names.get(&v.name) {
                            Some(Named::Struct(s)) if !is_root_name(&v.name) => {
                                variants.push((v.id, *s))
                            }
                            _ => fail!(v.span, "union `{name}` variant `{}` must be a struct", v.name),
                        }
                    }
                    unions.push(variants);
                }
                ItemBody::Input(raw_fields) => {
                    if raw_fields.is_empty() {
                        fail!(item.name_span, "input `{name}` needs at least one field");
                    }
                    unique("field", name, raw_fields.iter().map(|f| (f.id, f.name.as_str(), f.span)))?;
                    let fields =
                        raw_fields.iter().map(|rf| resolver.arg(rf, "input field")).collect::<Parsed<Vec<_>>>()?;
                    inputs.push((fields, item.name_span));
                }
                ItemBody::Enum(_) => {}
            }
        }
    }

    // An input may not contain itself: its values would have no end.
    fn reaches(inputs: &[(Vec<Arg>, Span)], from: usize, target: usize, seen: &mut HashSet<usize>) -> bool {
        inputs[from].0.iter().any(|f| match f.ty.base() {
            Kind::Input(i) => *i == target || (seen.insert(*i) && reaches(inputs, *i, target, seen)),
            _ => false,
        })
    }
    for (i, (_, span)) in inputs.iter().enumerate() {
        if reaches(&inputs, i, i, &mut HashSet::new()) {
            fail!(*span, "input `{}` contains itself", schema.inputs[i].name);
        }
    }

    for (def, fields) in schema.structs.iter_mut().zip(structs) {
        def.fields = fields;
    }
    for (def, variants) in schema.unions.iter_mut().zip(unions) {
        def.variants = variants;
    }
    for (def, (fields, _)) in schema.inputs.iter_mut().zip(inputs) {
        def.fields = fields;
    }
    schema.query = schema.structs.iter().position(|s| s.name == QUERY_ROOT);
    schema.mutation = schema.structs.iter().position(|s| s.name == MUTATION_ROOT);
    schema.subscription = schema.structs.iter().position(|s| s.name == SUBSCRIPTION_ROOT);
    Ok(schema)
}

/// Parse and validate, keeping positions. Never fails: a broken file gives
/// an [`Analysis`] with an error and whatever outline could be read.
pub fn analyze(src: &str) -> Analysis {
    let (mut toks, lex_error) = lex(src);
    toks.push(Token { tok: Tok::Eof, span: Span { start: src.len(), end: src.len() } });
    let mut parser = Parser { toks, pos: 0, items: Vec::new() };
    // A lexer error comes first in the text only if the parser got past
    // everything before it without complaint.
    let syntax_error = match (parser.items(), lex_error) {
        (Err(parse), Some(lex)) if parse.span.start < lex.span.start => Some(parse),
        (_, Some(lex)) => Some(lex),
        (Err(parse), None) => Some(parse),
        (Ok(()), None) => None,
    };
    let outline = outline(&parser.items);
    if let Some(error) = syntax_error {
        return Analysis { schema: None, error: Some(error), outline };
    }
    match resolve(&parser.items) {
        Ok(schema) => Analysis { schema: Some(schema), error: None, outline },
        Err(error) => Analysis { schema: None, error: Some(error), outline },
    }
}

pub(crate) fn parse(src: &str) -> Result<Schema> {
    let analysis = analyze(src);
    match (analysis.schema, analysis.error) {
        (Some(schema), _) => Ok(schema),
        (None, Some(e)) => Err(Error(format!("line {}: {}", line_of(src, e.span.start), e.message))),
        (None, None) => unreachable!("an analysis has a schema or an error"),
    }
}
