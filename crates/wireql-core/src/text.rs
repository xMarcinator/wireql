//! The text form of requests and responses.
//!
//! ```text
//! query { user(id: 1) { name posts(first: 2) { title } } }
//! mutation { createPost(post: {authorId: 1, title: "Hi", tags: ["a"]}) { id } }
//! query { search(text: "rust") { on User { name } on Post { title } } }
//! ```
//!
//! Fields and arguments go by name, enum values by name, bytes as `0x..`.
//! Commas are optional and `//` starts a comment. Values are read by the
//! type the schema gives them, so `1` is an `i32`, a `u64` or an `f64`
//! depending on where it stands.

use std::fmt::Write as _;

use wireql_schema::{bail, Error, Kind, Result, Scalar, Schema, Type};

use crate::query::{root, text_value, FieldSel, Op, Request, Sub};
use crate::response::Response;
use crate::value::Value;

struct Parser<'a> {
    schema: &'a Schema,
    text: &'a str,
    pos: usize,
}

pub(crate) fn parse(schema: &Schema, text: &str) -> Result<Request> {
    let mut p = Parser { schema, text, pos: 0 };
    let word = p.word("`query`, `mutation` or `subscription`")?;
    let op = match word {
        "query" => Op::Query,
        "mutation" => Op::Mutation,
        "subscription" => Op::Subscription,
        other => {
            p.pos -= other.len();
            return p.fail(format!("expected `query`, `mutation` or `subscription`, found `{other}`"));
        }
    };
    let root = root(schema, op)?;
    let selection = p.selection(root)?;
    if p.peek().is_some() {
        return p.fail("unexpected text after the request");
    }
    Ok(Request { op, selection })
}

impl<'a> Parser<'a> {
    fn fail<T>(&self, message: impl AsRef<str>) -> Result<T> {
        let before = &self.text[..self.pos.min(self.text.len())];
        let line = before.matches('\n').count() + 1;
        let column = before.rsplit('\n').next().map_or(0, |l| l.chars().count()) + 1;
        Err(Error(format!("line {line}, column {column}: {}", message.as_ref())))
    }

    /// The next character that is not whitespace, a comma or a comment.
    fn peek(&mut self) -> Option<char> {
        loop {
            let rest = &self.text[self.pos..];
            let c = rest.chars().next()?;
            if c.is_whitespace() || c == ',' {
                self.pos += c.len_utf8();
            } else if rest.starts_with("//") {
                self.pos += rest.find('\n').unwrap_or(rest.len());
            } else {
                return Some(c);
            }
        }
    }

    fn eat(&mut self, c: char) -> bool {
        if self.peek() == Some(c) {
            self.pos += c.len_utf8();
            true
        } else {
            false
        }
    }

    fn expect(&mut self, c: char) -> Result<()> {
        if self.eat(c) {
            return Ok(());
        }
        match self.peek() {
            Some(found) => self.fail(format!("expected `{c}`, found `{found}`")),
            None => self.fail(format!("expected `{c}`, found the end of the text")),
        }
    }

    /// Characters up to the next one `keep` rejects.
    fn take(&mut self, keep: impl Fn(char) -> bool) -> &'a str {
        self.peek();
        let rest = &self.text[self.pos..];
        let end = rest.find(|c| !keep(c)).unwrap_or(rest.len());
        self.pos += end;
        &rest[..end]
    }

    fn word(&mut self, what: &str) -> Result<&'a str> {
        let word = self.take(|c| c.is_ascii_alphanumeric() || c == '_');
        if word.is_empty() {
            return match self.peek() {
                Some(found) => self.fail(format!("expected {what}, found `{found}`")),
                None => self.fail(format!("expected {what}, found the end of the text")),
            };
        }
        Ok(word)
    }

    fn selection(&mut self, st: usize) -> Result<Vec<FieldSel>> {
        let schema = self.schema;
        let def = &schema.structs[st];
        self.expect('{')?;
        let mut out = Vec::new();
        while !self.eat('}') {
            let name = self.word("a field name or `}`")?;
            let Some(fd) = def.fields.iter().find(|f| f.name == name) else {
                self.pos -= name.len();
                return self.fail(format!("`{}` has no field `{name}`", def.name));
            };
            let mut args = Vec::new();
            if self.eat('(') {
                while !self.eat(')') {
                    let arg = self.word("an argument name or `)`")?;
                    let Some(ad) = fd.args.iter().find(|a| a.name == arg) else {
                        self.pos -= arg.len();
                        return self.fail(format!("`{}.{name}` has no argument `{arg}`", def.name));
                    };
                    self.expect(':')?;
                    args.push((ad.id, self.value(&ad.ty)?));
                }
            }
            let sub = match fd.ty.base() {
                Kind::Struct(s) => Sub::Object(self.selection(*s)?),
                Kind::Union(u) => {
                    let udef = &schema.unions[*u];
                    self.expect('{')?;
                    let mut variants = Vec::new();
                    while !self.eat('}') {
                        let on = self.word("`on` or `}`")?;
                        if on != "on" {
                            self.pos -= on.len();
                            return self.fail(format!("expected `on <variant> {{ .. }}`: `{}.{name}` is a union", def.name));
                        }
                        let variant = self.word("a variant name")?;
                        let Some((id, s)) = udef.variants.iter().find(|(_, s)| schema.structs[*s].name == variant) else {
                            self.pos -= variant.len();
                            return self.fail(format!("union `{}` has no variant `{variant}`", udef.name));
                        };
                        variants.push((*id, self.selection(*s)?));
                    }
                    Sub::Union(variants)
                }
                _ if self.peek() == Some('{') => {
                    return self.fail(format!("`{}.{name}` is a plain value and takes no selection", def.name))
                }
                _ => Sub::None,
            };
            out.push(FieldSel { id: fd.id, args, sub });
        }
        Ok(out)
    }

    fn value(&mut self, ty: &Type) -> Result<Value> {
        let schema = self.schema;
        let start = self.pos;
        // `null` wherever the type allows it; elsewhere it falls through to
        // the type's own error.
        if ty.nullable && self.text[self.skip()..].starts_with("null") {
            let word = self.word("a value")?;
            if word == "null" {
                return Ok(Value::Null);
            }
            self.pos = start;
        }
        let number = |c: char| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.' | '_');
        Ok(match &ty.kind {
            Kind::Scalar(Scalar::Bool) => match self.word("`true` or `false`")? {
                "true" => Value::Bool(true),
                "false" => Value::Bool(false),
                other => return self.fail_at(start, format!("expected `true` or `false`, found `{other}`")),
            },
            Kind::Scalar(s @ (Scalar::I32 | Scalar::I64)) => {
                let text = self.take(number);
                match text.parse::<i64>() {
                    Ok(n) if *s == Scalar::I64 || i32::try_from(n).is_ok() => Value::Int(n),
                    _ => return self.fail_at(start, format!("expected a whole number that fits {}, found `{text}`", scalar_name(*s))),
                }
            }
            Kind::Scalar(s @ (Scalar::U32 | Scalar::U64)) => {
                let text = self.take(number);
                match text.parse::<u64>() {
                    Ok(n) if *s == Scalar::U64 || u32::try_from(n).is_ok() => Value::UInt(n),
                    _ => return self.fail_at(start, format!("expected a whole number from 0 that fits {}, found `{text}`", scalar_name(*s))),
                }
            }
            Kind::Scalar(Scalar::F32) => {
                let text = self.take(number);
                Value::F32(text.parse().or_else(|_| self.fail_at(start, format!("expected a number, found `{text}`")))?)
            }
            Kind::Scalar(Scalar::F64) => {
                let text = self.take(number);
                Value::F64(text.parse().or_else(|_| self.fail_at(start, format!("expected a number, found `{text}`")))?)
            }
            Kind::Scalar(Scalar::String) => Value::Str(self.string()?),
            Kind::Scalar(Scalar::Bytes) => {
                let text = self.take(|c| c.is_ascii_alphanumeric());
                let digits = text.strip_prefix("0x").filter(|d| d.len() % 2 == 0 && d.bytes().all(|b| b.is_ascii_hexdigit()));
                let Some(digits) = digits else {
                    return self.fail_at(start, format!("expected bytes as `0x` and pairs of hex digits, found `{text}`"));
                };
                Value::Bytes((0..digits.len()).step_by(2).map(|i| u8::from_str_radix(&digits[i..i + 2], 16).expect("hex")).collect())
            }
            Kind::Enum(e) => {
                let def = &schema.enums[*e];
                // `#3` names a value by id: what `to_text` prints for one it does not know.
                if self.eat('#') {
                    let text = self.take(|c| c.is_ascii_digit());
                    return match text.parse() {
                        Ok(id) => Ok(Value::Enum(id)),
                        Err(_) => self.fail_at(start, "expected an enum value id after `#`"),
                    };
                }
                let name = self.word(&format!("a value of enum `{}`", def.name))?;
                match def.values.iter().find(|(_, n)| n == name) {
                    Some((id, _)) => Value::Enum(*id),
                    None => {
                        let known: Vec<&str> = def.values.iter().map(|(_, n)| n.as_str()).collect();
                        return self.fail_at(start, format!("enum `{}` has no value `{name}`; it has {}", def.name, known.join(", ")));
                    }
                }
            }
            Kind::List(item) => {
                self.expect('[')?;
                let mut xs = Vec::new();
                while !self.eat(']') {
                    xs.push(self.value(item)?);
                }
                Value::List(xs)
            }
            Kind::Input(i) => {
                let def = &schema.inputs[*i];
                self.expect('{')?;
                let mut pairs: Vec<(u32, Value)> = Vec::new();
                while !self.eat('}') {
                    let at = self.skip();
                    let name = self.word("a field name or `}`")?;
                    let Some(fd) = def.fields.iter().find(|f| f.name == name) else {
                        return self.fail_at(at, format!("input `{}` has no field `{name}`", def.name));
                    };
                    if pairs.iter().any(|(id, _)| *id == fd.id) {
                        return self.fail_at(at, format!("field `{name}` of input `{}` is given twice", def.name));
                    }
                    self.expect(':')?;
                    pairs.push((fd.id, self.value(&fd.ty)?));
                }
                // The wire form wants ascending ids; the text form any order.
                pairs.sort_by_key(|(id, _)| *id);
                Value::Input(pairs)
            }
            Kind::Struct(_) | Kind::Union(_) => return self.fail("internal: a struct cannot be an argument"),
        })
    }

    /// The position of the next significant character.
    fn skip(&mut self) -> usize {
        self.peek();
        self.pos
    }

    fn fail_at<T>(&mut self, pos: usize, message: impl AsRef<str>) -> Result<T> {
        self.pos = pos;
        self.pos = self.skip();
        self.fail(message)
    }

    /// A quoted string with the escapes Rust's `{:?}` writes.
    fn string(&mut self) -> Result<String> {
        self.expect('"')?;
        let mut out = String::new();
        let mut chars = self.text[self.pos..].char_indices();
        while let Some((i, c)) = chars.next() {
            match c {
                '"' => {
                    self.pos += i + 1;
                    return Ok(out);
                }
                '\\' => match chars.next().map(|(_, c)| c) {
                    Some('n') => out.push('\n'),
                    Some('r') => out.push('\r'),
                    Some('t') => out.push('\t'),
                    Some('0') => out.push('\0'),
                    Some(c @ ('"' | '\'' | '\\')) => out.push(c),
                    Some('u') => {
                        let hex: String = chars.by_ref().map(|(_, c)| c).skip_while(|c| *c == '{').take_while(|c| *c != '}').collect();
                        match u32::from_str_radix(&hex, 16).ok().and_then(char::from_u32) {
                            Some(c) => out.push(c),
                            None => {
                                self.pos += i;
                                return self.fail("unknown `\\u{..}` escape");
                            }
                        }
                    }
                    _ => {
                        self.pos += i;
                        return self.fail("unknown string escape");
                    }
                },
                c => out.push(c),
            }
        }
        self.pos = self.text.len();
        self.fail("unterminated string")
    }
}

fn scalar_name(s: Scalar) -> &'static str {
    match s {
        Scalar::Bool => "bool",
        Scalar::I32 => "i32",
        Scalar::I64 => "i64",
        Scalar::U32 => "u32",
        Scalar::U64 => "u64",
        Scalar::F32 => "f32",
        Scalar::F64 => "f64",
        Scalar::String => "string",
        Scalar::Bytes => "bytes",
    }
}

// ---------------------------------------------------------------- responses

impl Response {
    /// A human-readable rendering of the response to `request`, with field
    /// names: for logs, and for answering requests that came in as text.
    ///
    /// ```text
    /// { user: { name: "Ada", posts: [{ title: "Why Rust" }] } }
    /// error at user.email: email is private
    /// ```
    pub fn to_text(&self, schema: &Schema, request: &Request) -> Result<String> {
        let root = root(schema, request.op)?;
        let mut out = String::new();
        match &self.data {
            Some(data) => object(schema, root, &request.selection, data, &mut out)?,
            None => out.push_str("failed"),
        }
        for error in &self.errors {
            out.push_str("\nerror");
            if !error.path.is_empty() {
                out.push_str(" at ");
                path(schema, root, &request.selection, self.data.as_ref(), &error.path, &mut out);
            }
            let _ = write!(out, ": {}", error.message);
        }
        Ok(out)
    }
}

fn object(schema: &Schema, st: usize, sel: &[FieldSel], v: &Value, out: &mut String) -> Result<()> {
    let def = &schema.structs[st];
    let Value::Object(items) = v else { bail!("expected an object for `{}`, found {v:?}", def.name) };
    if items.len() != sel.len() {
        bail!("object for `{}` has {} values but {} fields were selected", def.name, items.len(), sel.len());
    }
    if sel.is_empty() {
        out.push_str("{}");
        return Ok(());
    }
    out.push_str("{ ");
    for (i, (f, item)) in sel.iter().zip(items).enumerate() {
        let Some(fd) = def.field(f.id) else { bail!("`{}` has no field with id {}", def.name, f.id) };
        if i > 0 {
            out.push_str(", ");
        }
        let _ = write!(out, "{}: ", fd.name);
        value(schema, &fd.ty, &f.sub, item, out)?;
    }
    out.push_str(" }");
    Ok(())
}

fn value(schema: &Schema, ty: &Type, sub: &Sub, v: &Value, out: &mut String) -> Result<()> {
    match (&ty.kind, sub, v) {
        (_, _, Value::Null) => out.push_str("null"),
        (Kind::List(item), _, Value::List(xs)) => {
            out.push('[');
            for (i, x) in xs.iter().enumerate() {
                if i > 0 {
                    out.push_str(", ");
                }
                value(schema, item, sub, x, out)?;
            }
            out.push(']');
        }
        (Kind::Struct(s), Sub::Object(sel), v) => object(schema, *s, sel, v, out)?,
        // A variant the request did not select.
        (Kind::Union(_), _, Value::Union(0, _)) => out.push_str("unknown"),
        (Kind::Union(u), Sub::Union(variants), Value::Union(id, inner)) => {
            let found = schema.unions[*u].variant(*id).zip(variants.iter().find(|(vid, _)| vid == id));
            let Some((s, (_, sel))) = found else { bail!("union `{}` has no selected variant {id}", schema.unions[*u].name) };
            let _ = write!(out, "{} ", schema.structs[s].name);
            object(schema, s, sel, inner, out)?;
        }
        (Kind::Scalar(_) | Kind::Enum(_), Sub::None, v) => text_value(schema, ty, v, out),
        _ => bail!("value {v:?} does not fit the selection"),
    }
    Ok(())
}

/// Render an error path as `user.posts[1].title`. Paths count selection
/// and list indices; whatever cannot be named is printed as a number.
fn path(schema: &Schema, st: usize, sel: &[FieldSel], data: Option<&Value>, path: &[u32], out: &mut String) {
    let (mut st, mut sel, mut data, mut rest) = (st, sel, data, path);
    let mut first = true;
    'fields: while let Some((index, tail)) = rest.split_first() {
        let named = sel.get(*index as usize).and_then(|f| schema.structs[st].field(f.id).map(|fd| (f, fd)));
        let Some((f, fd)) = named else { break };
        let _ = write!(out, "{}{}", if first { "" } else { "." }, fd.name);
        first = false;
        rest = tail;
        data = match data {
            Some(Value::Object(items)) => items.get(*index as usize),
            _ => None,
        };
        let mut ty = &fd.ty;
        while let Kind::List(item) = &ty.kind {
            let Some((i, tail)) = rest.split_first() else { return };
            let _ = write!(out, "[{i}]");
            rest = tail;
            ty = item;
            data = match data {
                Some(Value::List(xs)) => xs.get(*i as usize),
                _ => None,
            };
        }
        match (&ty.kind, &f.sub) {
            (Kind::Struct(s), Sub::Object(inner)) => (st, sel) = (*s, inner),
            // Which variant the path runs through is only known from the data.
            (Kind::Union(u), Sub::Union(variants)) => match data {
                Some(Value::Union(id, inner)) if *id != 0 => {
                    let found = schema.unions[*u].variant(*id).zip(variants.iter().find(|(vid, _)| vid == id));
                    let Some((s, (_, inner_sel))) = found else { break 'fields };
                    (st, sel, data) = (s, inner_sel, Some(&**inner));
                }
                _ => break 'fields,
            },
            _ => break,
        }
    }
    for index in rest {
        let _ = write!(out, "{}{index}", if first { "" } else { "." });
        first = false;
    }
}
