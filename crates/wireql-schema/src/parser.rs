use std::collections::{HashMap, HashSet};

use crate::{
    bail, Arg, Enum, Error, Field, Kind, Literal, Result, Scalar, Schema, Struct, Type, Union,
    MUTATION_ROOT, QUERY_ROOT,
};

// ---------------------------------------------------------------- lexer

#[derive(Debug, Clone, PartialEq)]
enum Tok {
    Ident(String),
    Num(String),
    Str(String),
    P(char),
    Eof,
}

fn lex(src: &str) -> Result<Vec<(Tok, usize)>> {
    let cs: Vec<char> = src.chars().collect();
    let mut out = Vec::new();
    let mut i = 0;
    let mut line = 1;
    while i < cs.len() {
        let c = cs[i];
        if c == '\n' {
            line += 1;
            i += 1;
        } else if c.is_whitespace() {
            i += 1;
        } else if c == '/' && cs.get(i + 1) == Some(&'/') {
            while i < cs.len() && cs[i] != '\n' {
                i += 1;
            }
        } else if c.is_ascii_alphabetic() || c == '_' {
            let start = i;
            while i < cs.len() && (cs[i].is_ascii_alphanumeric() || cs[i] == '_') {
                i += 1;
            }
            out.push((Tok::Ident(cs[start..i].iter().collect()), line));
        } else if c.is_ascii_digit()
            || (c == '-' && cs.get(i + 1).is_some_and(|n| n.is_ascii_digit()))
        {
            let start = i;
            i += 1;
            while i < cs.len() && (cs[i].is_ascii_digit() || cs[i] == '.') {
                i += 1;
            }
            out.push((Tok::Num(cs[start..i].iter().collect()), line));
        } else if c == '"' {
            i += 1;
            let mut s = String::new();
            loop {
                match cs.get(i) {
                    None | Some('\n') => bail!("line {line}: unterminated string"),
                    Some('"') => break,
                    Some('\\') => {
                        i += 1;
                        match cs.get(i) {
                            Some('n') => s.push('\n'),
                            Some('t') => s.push('\t'),
                            Some('"') => s.push('"'),
                            Some('\\') => s.push('\\'),
                            _ => bail!("line {line}: unknown string escape"),
                        }
                    }
                    Some(ch) => s.push(*ch),
                }
                i += 1;
            }
            i += 1;
            out.push((Tok::Str(s), line));
        } else if "{}()[]:,?=".contains(c) {
            out.push((Tok::P(c), line));
            i += 1;
        } else {
            bail!("line {line}: unexpected character {c:?}");
        }
    }
    out.push((Tok::Eof, line));
    Ok(out)
}

// ---------------------------------------------------------------- raw syntax tree

struct RawType {
    kind: RawKind,
    nullable: bool,
    line: usize,
}

enum RawKind {
    Name(String),
    List(Box<RawType>),
}

struct RawArg {
    id: u32,
    name: String,
    ty: RawType,
    default: Option<Tok>,
    line: usize,
}

struct RawField {
    id: u32,
    name: String,
    args: Vec<RawArg>,
    ty: RawType,
    line: usize,
}

enum Item {
    Struct(String, Vec<RawField>, usize),
    Enum(String, Vec<(u32, String)>, usize),
    Union(String, Vec<(u32, String)>, usize),
}

struct Parser {
    toks: Vec<(Tok, usize)>,
    pos: usize,
}

impl Parser {
    fn peek(&self) -> &Tok {
        &self.toks[self.pos].0
    }

    fn line(&self) -> usize {
        self.toks[self.pos].1
    }

    fn next(&mut self) -> Tok {
        let t = self.toks[self.pos].0.clone();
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

    fn expect(&mut self, c: char) -> Result<()> {
        if !self.eat(c) {
            bail!("line {}: expected `{c}`, found {}", self.line(), describe(self.peek()));
        }
        Ok(())
    }

    fn ident(&mut self) -> Result<String> {
        let line = self.line();
        match self.next() {
            Tok::Ident(s) => Ok(s),
            t => bail!("line {line}: expected a name, found {}", describe(&t)),
        }
    }

    fn id(&mut self) -> Result<u32> {
        let line = self.line();
        match self.next() {
            Tok::Num(s) => match s.parse::<u32>() {
                Ok(n) if n >= 1 => Ok(n),
                _ => bail!("line {line}: ids must be whole numbers from 1 upward, found `{s}`"),
            },
            t => bail!("line {line}: expected a numeric id, found {}", describe(&t)),
        }
    }

    fn items(&mut self) -> Result<Vec<Item>> {
        let mut items = Vec::new();
        while *self.peek() != Tok::Eof {
            let line = self.line();
            let kw = self.ident()?;
            match kw.as_str() {
                "struct" => {
                    let name = self.ident()?;
                    if name == QUERY_ROOT || name == MUTATION_ROOT {
                        bail!("line {line}: `{name}` is reserved; use a `query {{ }}` or `mutation {{ }}` block");
                    }
                    items.push(Item::Struct(name, self.fields()?, line));
                }
                "query" => items.push(Item::Struct(QUERY_ROOT.into(), self.fields()?, line)),
                "mutation" => items.push(Item::Struct(MUTATION_ROOT.into(), self.fields()?, line)),
                "enum" => {
                    let name = self.ident()?;
                    items.push(Item::Enum(name, self.numbered_names()?, line));
                }
                "union" => {
                    let name = self.ident()?;
                    items.push(Item::Union(name, self.numbered_names()?, line));
                }
                other => bail!(
                    "line {line}: expected `struct`, `enum`, `union`, `query` or `mutation`, found `{other}`"
                ),
            }
        }
        Ok(items)
    }

    fn numbered_names(&mut self) -> Result<Vec<(u32, String)>> {
        self.expect('{')?;
        let mut out = Vec::new();
        while !self.eat('}') {
            let id = self.id()?;
            self.expect(':')?;
            out.push((id, self.ident()?));
            self.eat(',');
        }
        Ok(out)
    }

    fn fields(&mut self) -> Result<Vec<RawField>> {
        self.expect('{')?;
        let mut out = Vec::new();
        while !self.eat('}') {
            let line = self.line();
            let id = self.id()?;
            self.expect(':')?;
            let name = self.ident()?;
            let mut args = Vec::new();
            if self.eat('(') {
                while !self.eat(')') {
                    let line = self.line();
                    let id = self.id()?;
                    self.expect(':')?;
                    let name = self.ident()?;
                    let ty = self.ty()?;
                    let default = if self.eat('=') { Some(self.next()) } else { None };
                    args.push(RawArg { id, name, ty, default, line });
                    self.eat(',');
                }
            }
            let ty = self.ty()?;
            self.eat(',');
            out.push(RawField { id, name, args, ty, line });
        }
        Ok(out)
    }

    fn ty(&mut self) -> Result<RawType> {
        let line = self.line();
        let kind = if self.eat('[') {
            let inner = self.ty()?;
            self.expect(']')?;
            RawKind::List(Box::new(inner))
        } else {
            RawKind::Name(self.ident()?)
        };
        let nullable = self.eat('?');
        Ok(RawType { kind, nullable, line })
    }
}

fn describe(t: &Tok) -> String {
    match t {
        Tok::Ident(s) | Tok::Num(s) => format!("`{s}`"),
        Tok::Str(s) => format!("{s:?}"),
        Tok::P(c) => format!("`{c}`"),
        Tok::Eof => "end of file".into(),
    }
}

// ---------------------------------------------------------------- resolving

#[derive(Clone, Copy)]
enum Named {
    Struct(usize),
    Enum(usize),
    Union(usize),
}

struct Resolver<'a> {
    names: HashMap<String, Named>,
    schema: &'a Schema,
}

impl Resolver<'_> {
    fn ty(&self, raw: &RawType) -> Result<Type> {
        let kind = match &raw.kind {
            RawKind::List(inner) => Kind::List(Box::new(self.ty(inner)?)),
            RawKind::Name(name) => {
                if let Some(s) = Scalar::from_name(name) {
                    Kind::Scalar(s)
                } else {
                    match self.names.get(name) {
                        Some(Named::Struct(i)) => {
                            if name == QUERY_ROOT || name == MUTATION_ROOT {
                                bail!("line {}: `{name}` cannot be used as a field type", raw.line);
                            }
                            Kind::Struct(*i)
                        }
                        Some(Named::Enum(i)) => Kind::Enum(*i),
                        Some(Named::Union(i)) => Kind::Union(*i),
                        None => bail!("line {}: unknown type `{name}`", raw.line),
                    }
                }
            }
        };
        Ok(Type { kind, nullable: raw.nullable })
    }

    fn literal(&self, tok: &Tok, ty: &Type, line: usize) -> Result<Literal> {
        let mismatch = || Error(format!("line {line}: default {} does not fit the argument type", describe(tok)));
        if *tok == Tok::Ident("null".into()) {
            if !ty.nullable {
                bail!("line {line}: default `null` on a non-nullable argument");
            }
            return Ok(Literal::Null);
        }
        Ok(match (&ty.kind, tok) {
            (Kind::Scalar(Scalar::Bool), Tok::Ident(s)) if s == "true" => Literal::Bool(true),
            (Kind::Scalar(Scalar::Bool), Tok::Ident(s)) if s == "false" => Literal::Bool(false),
            (Kind::Scalar(Scalar::I32), Tok::Num(s)) => {
                Literal::Int(s.parse::<i32>().map_err(|_| mismatch())? as i64)
            }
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
                    None => bail!("line {line}: enum `{}` has no value `{s}`", def.name),
                }
            }
            (Kind::Scalar(Scalar::Bytes) | Kind::List(_), _) => {
                bail!("line {line}: defaults are not supported for bytes and list arguments")
            }
            _ => return Err(mismatch()),
        })
    }
}

fn unique<'a>(what: &str, owner: &str, line: usize, items: impl Iterator<Item = (u32, &'a str)>) -> Result<()> {
    let mut ids = HashSet::new();
    let mut names = HashSet::new();
    for (id, name) in items {
        if !ids.insert(id) {
            bail!("line {line}: {what} id {id} is used twice in `{owner}`");
        }
        if !names.insert(name) {
            bail!("line {line}: {what} `{name}` is declared twice in `{owner}`");
        }
    }
    Ok(())
}

pub(crate) fn parse(src: &str) -> Result<Schema> {
    let items = Parser { toks: lex(src)?, pos: 0 }.items()?;

    // Pass 1: register every type name, so types can refer to each other in any order.
    let mut schema = Schema::default();
    let mut names: HashMap<String, Named> = HashMap::new();
    for item in &items {
        let (name, line, named) = match item {
            Item::Struct(name, _, line) => {
                schema.structs.push(Struct { name: name.clone(), fields: Vec::new() });
                (name, line, Named::Struct(schema.structs.len() - 1))
            }
            Item::Enum(name, values, line) => {
                unique("value", name, *line, values.iter().map(|(i, n)| (*i, n.as_str())))?;
                schema.enums.push(Enum { name: name.clone(), values: values.clone() });
                (name, line, Named::Enum(schema.enums.len() - 1))
            }
            Item::Union(name, _, line) => {
                schema.unions.push(Union { name: name.clone(), variants: Vec::new() });
                (name, line, Named::Union(schema.unions.len() - 1))
            }
        };
        if Scalar::from_name(name).is_some() {
            bail!("line {line}: `{name}` is a built-in scalar name");
        }
        if names.insert(name.clone(), named).is_some() {
            bail!("line {line}: `{name}` is declared twice");
        }
    }

    // Pass 2: resolve fields, arguments and union variants.
    let mut structs: Vec<Vec<Field>> = Vec::new();
    let mut unions: Vec<Vec<(u32, usize)>> = Vec::new();
    {
        let resolver = Resolver { names, schema: &schema };
        for item in &items {
            match item {
                Item::Struct(name, raw_fields, line) => {
                    unique("field", name, *line, raw_fields.iter().map(|f| (f.id, f.name.as_str())))?;
                    let mut fields = Vec::new();
                    for rf in raw_fields {
                        let owner = format!("{name}.{}", rf.name);
                        unique("argument", &owner, rf.line, rf.args.iter().map(|a| (a.id, a.name.as_str())))?;
                        let mut args = Vec::new();
                        for ra in &rf.args {
                            let ty = resolver.ty(&ra.ty)?;
                            if !ty.is_leaf() {
                                bail!(
                                    "line {}: argument `{}` must be a scalar, an enum or a list of those",
                                    ra.line,
                                    ra.name
                                );
                            }
                            let default = match &ra.default {
                                Some(tok) => Some(resolver.literal(tok, &ty, ra.line)?),
                                None => None,
                            };
                            args.push(Arg { id: ra.id, name: ra.name.clone(), ty, default });
                        }
                        fields.push(Field { id: rf.id, name: rf.name.clone(), args, ty: resolver.ty(&rf.ty)? });
                    }
                    structs.push(fields);
                }
                Item::Union(name, raw_variants, line) => {
                    unique("variant", name, *line, raw_variants.iter().map(|(i, n)| (*i, n.as_str())))?;
                    let mut variants = Vec::new();
                    for (id, target) in raw_variants {
                        match resolver.names.get(target) {
                            Some(Named::Struct(s)) if target != QUERY_ROOT && target != MUTATION_ROOT => {
                                variants.push((*id, *s))
                            }
                            _ => bail!("line {line}: union `{name}` variant `{target}` must be a struct"),
                        }
                    }
                    unions.push(variants);
                }
                Item::Enum(..) => {}
            }
        }
    }

    for (def, fields) in schema.structs.iter_mut().zip(structs) {
        def.fields = fields;
    }
    for (def, variants) in schema.unions.iter_mut().zip(unions) {
        def.variants = variants;
    }
    schema.query = schema.structs.iter().position(|s| s.name == QUERY_ROOT);
    schema.mutation = schema.structs.iter().position(|s| s.name == MUTATION_ROOT);
    Ok(schema)
}
