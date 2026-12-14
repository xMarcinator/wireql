use std::collections::HashSet;
use std::fmt::Write as _;

use wireql_schema::{bail, Error, Field, Kind, Result, Schema, Struct, Type};

use crate::value::{check_leaf, read_leaf, write_leaf, Value};
use crate::wire::{Reader, Writer};

/// Wire format version, the first byte of every request.
pub const VERSION: u8 = 1;

/// Deepest allowed nesting of selections.
const MAX_DEPTH: usize = 64;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Op {
    Query = 0,
    Mutation = 1,
    /// A stream of responses. Selects exactly one field of the
    /// `subscription { }` root; every event is a response to this request.
    Subscription = 2,
}

impl Op {
    pub fn keyword(self) -> &'static str {
        match self {
            Op::Query => "query",
            Op::Mutation => "mutation",
            Op::Subscription => "subscription",
        }
    }
}

/// One selected field: its id, its arguments and what is selected beneath it.
#[derive(Debug, Clone, PartialEq)]
pub struct FieldSel {
    pub id: u32,
    /// `(argument id, value)` pairs. Omitted arguments take their default.
    pub args: Vec<(u32, Value)>,
    pub sub: Sub,
}

/// What is selected beneath a field.
#[derive(Debug, Clone, PartialEq)]
pub enum Sub {
    /// The field is a scalar, an enum or a list of those.
    None,
    /// The field is a struct (or list of structs).
    Object(Vec<FieldSel>),
    /// The field is a union: one selection per variant id. Variants left out
    /// come back as variant 0.
    Union(Vec<(u32, Vec<FieldSel>)>),
}

#[derive(Debug, Clone, PartialEq)]
pub struct Request {
    pub op: Op,
    pub selection: Vec<FieldSel>,
}

pub(crate) fn root(schema: &Schema, op: Op) -> Result<usize> {
    let root = match op {
        Op::Query => schema.query,
        Op::Mutation => schema.mutation,
        Op::Subscription => schema.subscription,
    };
    root.ok_or_else(|| Error(format!("the schema declares no `{}` block", op.keyword())))
}

impl Request {
    /// Encode to bytes, validating against the schema on the way.
    pub fn encode(&self, schema: &Schema) -> Result<Vec<u8>> {
        let root = root(schema, self.op)?;
        self.check_shape()?;
        let mut w = Writer::new();
        w.u8(VERSION);
        w.u8(self.op as u8);
        write_selection(schema, root, &self.selection, &mut w, 0, false)?;
        Ok(w.into_bytes())
    }

    /// Decode from bytes. A request that decodes is fully valid for the schema.
    pub fn decode(schema: &Schema, bytes: &[u8]) -> Result<Request> {
        let mut r = Reader::new(bytes);
        let version = r.u8()?;
        if version != VERSION {
            bail!("unsupported wire version {version}");
        }
        let op = match r.u8()? {
            0 => Op::Query,
            1 => Op::Mutation,
            2 => Op::Subscription,
            n => bail!("unknown operation kind {n}"),
        };
        let root = root(schema, op)?;
        let selection = read_selection(schema, root, &mut r, 0, false)?;
        if !r.is_empty() {
            bail!("{} unexpected bytes after the request", r.remaining());
        }
        let request = Request { op, selection };
        request.check_shape()?;
        Ok(request)
    }

    /// Whether the bytes are a subscription request, going by their header
    /// alone. Lets a transport pick a streaming reply before decoding.
    pub fn is_subscription(bytes: &[u8]) -> bool {
        matches!(bytes, [VERSION, 2, ..])
    }

    fn check_shape(&self) -> Result<()> {
        if self.op == Op::Subscription && self.selection.len() != 1 {
            bail!("a subscription selects exactly one field, found {}", self.selection.len());
        }
        Ok(())
    }

    /// Parse the text form: what [`Request::to_text`] prints. The result is
    /// valid for the schema.
    ///
    /// ```text
    /// query { user(id: 1) { name posts(first: 2) { title } } }
    /// ```
    pub fn parse(schema: &Schema, text: &str) -> Result<Request> {
        let request = crate::text::parse(schema, text)?;
        // Encoding runs every check a request has to pass.
        request.encode(schema)?;
        Ok(request)
    }

    /// A human-readable rendering, for logs and debugging. [`Request::parse`]
    /// reads it back.
    pub fn to_text(&self, schema: &Schema) -> Result<String> {
        let root = root(schema, self.op)?;
        let mut out = String::from(self.op.keyword());
        text_selection(schema, root, &self.selection, &mut out)?;
        Ok(out)
    }
}

fn field(def: &Struct, id: u32) -> Result<&Field> {
    def.field(id)
        .ok_or_else(|| Error(format!("`{}` has no field with id {id}", def.name)))
}

fn check_args(schema: &Schema, def: &Struct, fd: &Field, args: &[(u32, Value)]) -> Result<()> {
    let mut seen = HashSet::new();
    for (id, v) in args {
        let Some(ad) = fd.arg(*id) else {
            bail!("`{}.{}` has no argument with id {id}", def.name, fd.name);
        };
        if !seen.insert(*id) {
            bail!("argument `{}` of `{}.{}` is given twice", ad.name, def.name, fd.name);
        }
        check_leaf(schema, &ad.ty, v)
            .map_err(|e| Error(format!("argument `{}` of `{}.{}`: {e}", ad.name, def.name, fd.name)))?;
    }
    for ad in &fd.args {
        if ad.is_required() && !seen.contains(&ad.id) {
            bail!("`{}.{}` is missing required argument `{}`", def.name, fd.name, ad.name);
        }
    }
    Ok(())
}

fn write_selection(
    schema: &Schema,
    st: usize,
    sel: &[FieldSel],
    w: &mut Writer,
    depth: usize,
    allow_empty: bool,
) -> Result<()> {
    let def = &schema.structs[st];
    if depth > MAX_DEPTH {
        bail!("selection is nested deeper than {MAX_DEPTH} levels");
    }
    if sel.is_empty() && !allow_empty {
        bail!("empty selection on `{}`", def.name);
    }
    w.varint(sel.len() as u64);
    for f in sel {
        let fd = field(def, f.id)?;
        w.varint(f.id as u64);
        check_args(schema, def, fd, &f.args)?;
        if !fd.args.is_empty() {
            w.varint(f.args.len() as u64);
            for (id, v) in &f.args {
                w.varint(*id as u64);
                write_leaf(schema, w, &fd.arg(*id).expect("checked").ty, v)?;
            }
        }
        match (fd.ty.base(), &f.sub) {
            (Kind::Struct(s), Sub::Object(inner)) => {
                write_selection(schema, *s, inner, w, depth + 1, false)?;
            }
            (Kind::Union(u), Sub::Union(variants)) => {
                let udef = &schema.unions[*u];
                let mut seen = HashSet::new();
                w.varint(variants.len() as u64);
                for (vid, inner) in variants {
                    let Some(s) = udef.variant(*vid) else {
                        bail!("union `{}` has no variant with id {vid}", udef.name);
                    };
                    if !seen.insert(*vid) {
                        bail!("variant {vid} of union `{}` is selected twice", udef.name);
                    }
                    w.varint(*vid as u64);
                    write_selection(schema, s, inner, w, depth + 1, true)?;
                }
            }
            (Kind::Struct(_) | Kind::Union(_), _) => {
                bail!("`{}.{}` needs a selection of the matching kind", def.name, fd.name)
            }
            (_, Sub::None) => {}
            _ => bail!("`{}.{}` is a plain value and takes no selection", def.name, fd.name),
        }
    }
    Ok(())
}

fn read_selection(
    schema: &Schema,
    st: usize,
    r: &mut Reader,
    depth: usize,
    allow_empty: bool,
) -> Result<Vec<FieldSel>> {
    let def = &schema.structs[st];
    if depth > MAX_DEPTH {
        bail!("selection is nested deeper than {MAX_DEPTH} levels");
    }
    let n = r.count()?;
    if n == 0 && !allow_empty {
        bail!("empty selection on `{}`", def.name);
    }
    let mut sel = Vec::with_capacity(n);
    for _ in 0..n {
        let id = r.u32()?;
        let fd = field(def, id)?;
        let mut args = Vec::new();
        if !fd.args.is_empty() {
            for _ in 0..r.count()? {
                let aid = r.u32()?;
                let Some(ad) = fd.arg(aid) else {
                    bail!("`{}.{}` has no argument with id {aid}", def.name, fd.name);
                };
                args.push((aid, read_leaf(schema, r, &ad.ty)?));
            }
        }
        check_args(schema, def, fd, &args)?;
        let sub = match fd.ty.base() {
            Kind::Struct(s) => Sub::Object(read_selection(schema, *s, r, depth + 1, false)?),
            Kind::Union(u) => {
                let udef = &schema.unions[*u];
                let mut seen = HashSet::new();
                let mut variants = Vec::new();
                for _ in 0..r.count()? {
                    let vid = r.u32()?;
                    let Some(s) = udef.variant(vid) else {
                        bail!("union `{}` has no variant with id {vid}", udef.name);
                    };
                    if !seen.insert(vid) {
                        bail!("variant {vid} of union `{}` is selected twice", udef.name);
                    }
                    variants.push((vid, read_selection(schema, s, r, depth + 1, true)?));
                }
                Sub::Union(variants)
            }
            _ => Sub::None,
        };
        sel.push(FieldSel { id, args, sub });
    }
    Ok(sel)
}

fn text_selection(schema: &Schema, st: usize, sel: &[FieldSel], out: &mut String) -> Result<()> {
    let def = &schema.structs[st];
    out.push_str(" {");
    for f in sel {
        let fd = field(def, f.id)?;
        let _ = write!(out, " {}", fd.name);
        if !f.args.is_empty() {
            out.push('(');
            for (i, (id, v)) in f.args.iter().enumerate() {
                let Some(ad) = fd.arg(*id) else {
                    bail!("`{}.{}` has no argument with id {id}", def.name, fd.name);
                };
                if i > 0 {
                    out.push_str(", ");
                }
                let _ = write!(out, "{}: ", ad.name);
                text_value(schema, &ad.ty, v, out);
            }
            out.push(')');
        }
        match (fd.ty.base(), &f.sub) {
            (Kind::Struct(s), Sub::Object(inner)) => text_selection(schema, *s, inner, out)?,
            (Kind::Union(u), Sub::Union(variants)) => {
                out.push_str(" {");
                for (vid, inner) in variants {
                    let Some(s) = schema.unions[*u].variant(*vid) else {
                        bail!("union `{}` has no variant with id {vid}", schema.unions[*u].name);
                    };
                    let _ = write!(out, " on {}", schema.structs[s].name);
                    text_selection(schema, s, inner, out)?;
                }
                out.push_str(" }");
            }
            _ => {}
        }
    }
    out.push_str(" }");
    Ok(())
}

pub(crate) fn text_value(schema: &Schema, ty: &Type, v: &Value, out: &mut String) {
    let _ = match (v, &ty.kind) {
        (Value::Null, _) => write!(out, "null"),
        (Value::Bool(b), _) => write!(out, "{b}"),
        (Value::Int(n), _) => write!(out, "{n}"),
        (Value::UInt(n), _) => write!(out, "{n}"),
        (Value::F32(f), _) => write!(out, "{f:?}"),
        (Value::F64(f), _) => write!(out, "{f:?}"),
        (Value::Str(s), _) => write!(out, "{s:?}"),
        (Value::Bytes(b), _) => {
            out.push_str("0x");
            b.iter().try_for_each(|x| write!(out, "{x:02x}"))
        }
        (Value::Enum(id), Kind::Enum(e)) => match schema.enums[*e].value_name(*id) {
            Some(name) => write!(out, "{name}"),
            None => write!(out, "#{id}"),
        },
        (Value::List(xs), Kind::List(item)) => {
            out.push('[');
            for (i, x) in xs.iter().enumerate() {
                if i > 0 {
                    out.push_str(", ");
                }
                text_value(schema, item, x, out);
            }
            out.push(']');
            Ok(())
        }
        (Value::Input(pairs), Kind::Input(i)) => {
            out.push('{');
            for (n, (id, x)) in pairs.iter().enumerate() {
                if n > 0 {
                    out.push_str(", ");
                }
                match schema.inputs[*i].field(*id) {
                    Some(fd) => {
                        let _ = write!(out, "{}: ", fd.name);
                        text_value(schema, &fd.ty, x, out);
                    }
                    None => {
                        let _ = write!(out, "#{id}: {x:?}");
                    }
                }
            }
            out.push('}');
            Ok(())
        }
        (other, _) => write!(out, "{other:?}"),
    };
}
