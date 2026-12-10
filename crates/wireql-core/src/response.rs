use wireql_schema::{bail, Error, Field, Kind, Result, Schema};

use crate::query::{root, FieldSel, Request, Sub};
use crate::value::{read_scalar, write_scalar, Value};
use crate::wire::{Reader, Writer};

/// An error raised while resolving one field.
#[derive(Debug, Clone, PartialEq)]
pub struct FieldError {
    /// Where it happened: selection indices and list indices from the root.
    pub path: Vec<u32>,
    pub message: String,
}

/// A decoded response. `data` is `None` when the whole request failed.
#[derive(Debug, Clone, PartialEq)]
pub struct Response {
    /// An [`Value::Object`] laid out like the request's root selection.
    pub data: Option<Value>,
    pub errors: Vec<FieldError>,
}

impl Response {
    /// A response for a request that failed as a whole.
    pub fn failure(message: impl Into<String>) -> Response {
        Response { data: None, errors: vec![FieldError { path: Vec::new(), message: message.into() }] }
    }

    /// Encode a failed response. Needs no schema or request, so it can be
    /// sent even when the request itself could not be decoded.
    pub fn encode_failure(&self) -> Vec<u8> {
        let mut w = Writer::new();
        w.u8(1);
        write_errors(&self.errors, &mut w);
        w.into_bytes()
    }

    /// Encode against the request it answers. The layout follows the
    /// request's selection, so no field tags are written.
    pub fn encode(&self, schema: &Schema, request: &Request) -> Result<Vec<u8>> {
        let Some(data) = &self.data else {
            return Ok(self.encode_failure());
        };
        let mut w = Writer::new();
        w.u8(0);
        write_object(schema, root(schema, request.op)?, &request.selection, data, &mut w)?;
        write_errors(&self.errors, &mut w);
        Ok(w.into_bytes())
    }

    /// Decode a response to the given request.
    pub fn decode(schema: &Schema, request: &Request, bytes: &[u8]) -> Result<Response> {
        let mut r = Reader::new(bytes);
        let data = match r.u8()? {
            0 => Some(read_object(schema, root(schema, request.op)?, &request.selection, &mut r)?),
            1 => None,
            n => bail!("unknown response status {n}"),
        };
        let mut errors = Vec::new();
        for _ in 0..r.count()? {
            let mut path = Vec::new();
            for _ in 0..r.count()? {
                path.push(r.u32()?);
            }
            errors.push(FieldError { path, message: r.string()? });
        }
        if !r.is_empty() {
            bail!("{} unexpected bytes after the response", r.remaining());
        }
        Ok(Response { data, errors })
    }
}

fn write_errors(errors: &[FieldError], w: &mut Writer) {
    w.varint(errors.len() as u64);
    for e in errors {
        w.varint(e.path.len() as u64);
        for p in &e.path {
            w.varint(*p as u64);
        }
        w.bytes(e.message.as_bytes());
    }
}

fn fields<'a>(schema: &'a Schema, st: usize, sel: &[FieldSel]) -> Result<Vec<&'a Field>> {
    let def = &schema.structs[st];
    sel.iter()
        .map(|f| def.field(f.id).ok_or_else(|| Error(format!("`{}` has no field with id {}", def.name, f.id))))
        .collect()
}

/// Object := null bitmap (one bit per *nullable* selected field, LSB first,
/// set = null), then the non-null values in selection order.
fn write_object(schema: &Schema, st: usize, sel: &[FieldSel], v: &Value, w: &mut Writer) -> Result<()> {
    let Value::Object(items) = v else {
        bail!("expected an object for `{}`, found {v:?}", schema.structs[st].name);
    };
    if items.len() != sel.len() {
        bail!("object for `{}` has {} values but {} fields were selected", schema.structs[st].name, items.len(), sel.len());
    }
    let defs = fields(schema, st, sel)?;
    let mut bitmap = vec![0u8; defs.iter().filter(|d| d.ty.nullable).count().div_ceil(8)];
    let mut bit = 0;
    for (fd, item) in defs.iter().zip(items) {
        let is_null = matches!(item, Value::Null);
        if fd.ty.nullable {
            if is_null {
                bitmap[bit / 8] |= 1 << (bit % 8);
            }
            bit += 1;
        } else if is_null {
            bail!("null in non-nullable field `{}.{}`", schema.structs[st].name, fd.name);
        }
    }
    w.raw(&bitmap);
    for ((fd, f), item) in defs.iter().zip(sel).zip(items) {
        if !matches!(item, Value::Null) {
            write_value(schema, &fd.ty.kind, &f.sub, item, w)?;
        }
    }
    Ok(())
}

fn write_value(schema: &Schema, kind: &Kind, sub: &Sub, v: &Value, w: &mut Writer) -> Result<()> {
    match kind {
        Kind::Input(_) => bail!("internal: an input cannot be a field type"),
        Kind::Scalar(_) | Kind::Enum(_) => write_scalar(w, kind, v),
        Kind::List(item) => {
            let Value::List(xs) = v else {
                bail!("expected a list, found {v:?}");
            };
            w.varint(xs.len() as u64);
            for x in xs {
                let is_null = matches!(x, Value::Null);
                if item.nullable {
                    w.u8(!is_null as u8);
                } else if is_null {
                    bail!("null item in a list of non-nullable items");
                }
                if !is_null {
                    write_value(schema, &item.kind, sub, x, w)?;
                }
            }
            Ok(())
        }
        Kind::Struct(s) => {
            let Sub::Object(sel) = sub else {
                bail!("internal: struct value without an object selection");
            };
            write_object(schema, *s, sel, v, w)
        }
        Kind::Union(u) => {
            let (Value::Union(vid, inner), Sub::Union(variants)) = (v, sub) else {
                bail!("expected a union value, found {v:?}");
            };
            w.varint(*vid as u64);
            if *vid == 0 {
                return Ok(());
            }
            let udef = &schema.unions[*u];
            let (Some((_, sel)), Some(s)) = (variants.iter().find(|(id, _)| id == vid), udef.variant(*vid)) else {
                bail!("variant {vid} of union `{}` was not selected", udef.name);
            };
            write_object(schema, s, sel, inner, w)
        }
    }
}

fn read_object(schema: &Schema, st: usize, sel: &[FieldSel], r: &mut Reader) -> Result<Value> {
    let defs = fields(schema, st, sel)?;
    let bitmap = r.take(defs.iter().filter(|d| d.ty.nullable).count().div_ceil(8))?;
    let mut bit = 0;
    let mut items = Vec::with_capacity(sel.len());
    for (fd, f) in defs.iter().zip(sel) {
        let mut is_null = false;
        if fd.ty.nullable {
            is_null = bitmap[bit / 8] & (1 << (bit % 8)) != 0;
            bit += 1;
        }
        items.push(if is_null { Value::Null } else { read_value(schema, &fd.ty.kind, &f.sub, r)? });
    }
    Ok(Value::Object(items))
}

fn read_value(schema: &Schema, kind: &Kind, sub: &Sub, r: &mut Reader) -> Result<Value> {
    match kind {
        Kind::Input(_) => bail!("internal: an input cannot be a field type"),
        Kind::Scalar(_) | Kind::Enum(_) => read_scalar(r, kind),
        Kind::List(item) => {
            let n = r.count()?;
            let mut xs = Vec::with_capacity(n);
            for _ in 0..n {
                let present = if item.nullable {
                    match r.u8()? {
                        0 => false,
                        1 => true,
                        b => bail!("invalid presence byte {b}"),
                    }
                } else {
                    true
                };
                xs.push(if present { read_value(schema, &item.kind, sub, r)? } else { Value::Null });
            }
            Ok(Value::List(xs))
        }
        Kind::Struct(s) => {
            let Sub::Object(sel) = sub else {
                bail!("internal: struct value without an object selection");
            };
            read_object(schema, *s, sel, r)
        }
        Kind::Union(u) => {
            let Sub::Union(variants) = sub else {
                bail!("internal: union value without a union selection");
            };
            let vid = r.u32()?;
            if vid == 0 {
                return Ok(Value::Union(0, Box::new(Value::Null)));
            }
            let udef = &schema.unions[*u];
            let (Some((_, sel)), Some(s)) = (variants.iter().find(|(id, _)| *id == vid), udef.variant(vid)) else {
                bail!("response holds variant {vid} of union `{}`, which was not selected", udef.name);
            };
            Ok(Value::Union(vid, Box::new(read_object(schema, s, sel, r)?)))
        }
    }
}
