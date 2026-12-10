use wireql_schema::{bail, Error, Kind, Literal, Result, Scalar, Schema, Type};

use crate::wire::{Reader, Writer};

/// A dynamically typed value: an argument, or a piece of a response.
#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    Null,
    Bool(bool),
    /// `i32` and `i64`.
    Int(i64),
    /// `u32` and `u64`.
    UInt(u64),
    F32(f32),
    F64(f64),
    Str(String),
    Bytes(Vec<u8>),
    /// The numeric id of an enum value.
    Enum(u32),
    List(Vec<Value>),
    /// The selected fields of a struct, in selection order.
    Object(Vec<Value>),
    /// A union: the variant id and its object. Variant 0 means the value is a
    /// variant the request did not select; its payload is `Null`.
    Union(u32, Box<Value>),
    /// An input argument: `(field id, value)` pairs in ascending id order.
    /// Fields left out take their default on the server.
    Input(Vec<(u32, Value)>),
}

/// Convert a Rust value into a [`Value`].
pub trait ToValue {
    fn to_value(&self) -> Value;
}

/// Convert a [`Value`] into a Rust value.
pub trait FromValue: Sized {
    fn from_value(v: Value) -> Result<Self>;
}

fn unexpected<T>(want: &str, got: &Value) -> Result<T> {
    bail!("expected {want}, found {got:?}")
}

macro_rules! scalar_impl {
    ($t:ty, $variant:ident, $want:literal) => {
        impl ToValue for $t {
            fn to_value(&self) -> Value {
                Value::$variant(self.clone().into())
            }
        }
        impl FromValue for $t {
            fn from_value(v: Value) -> Result<Self> {
                match v {
                    Value::$variant(x) => {
                        <$t>::try_from(x).map_err(|_| Error::new(concat!("value out of range for ", $want)))
                    }
                    other => unexpected($want, &other),
                }
            }
        }
    };
}

scalar_impl!(bool, Bool, "bool");
scalar_impl!(i32, Int, "i32");
scalar_impl!(i64, Int, "i64");
scalar_impl!(u32, UInt, "u32");
scalar_impl!(u64, UInt, "u64");
scalar_impl!(f32, F32, "f32");
scalar_impl!(f64, F64, "f64");
scalar_impl!(String, Str, "string");
scalar_impl!(Vec<u8>, Bytes, "bytes");

impl<T: ToValue> ToValue for Option<T> {
    fn to_value(&self) -> Value {
        match self {
            Some(x) => x.to_value(),
            None => Value::Null,
        }
    }
}

impl<T: FromValue> FromValue for Option<T> {
    fn from_value(v: Value) -> Result<Self> {
        match v {
            Value::Null => Ok(None),
            v => T::from_value(v).map(Some),
        }
    }
}

impl<T: ToValue> ToValue for Vec<T> {
    fn to_value(&self) -> Value {
        Value::List(self.iter().map(ToValue::to_value).collect())
    }
}

impl<T: FromValue> FromValue for Vec<T> {
    fn from_value(v: Value) -> Result<Self> {
        match v {
            Value::List(xs) => xs.into_iter().map(T::from_value).collect(),
            other => unexpected("a list", &other),
        }
    }
}

/// Turn a schema default into a [`Value`] of the argument's type.
pub fn literal_value(lit: &Literal, ty: &Type) -> Value {
    match lit {
        Literal::Null => Value::Null,
        Literal::Bool(b) => Value::Bool(*b),
        Literal::Int(n) => Value::Int(*n),
        Literal::UInt(n) => Value::UInt(*n),
        Literal::Float(f) => match ty.kind {
            Kind::Scalar(Scalar::F32) => Value::F32(*f as f32),
            _ => Value::F64(*f),
        },
        Literal::Str(s) => Value::Str(s.clone()),
        Literal::Enum(id) => Value::Enum(*id),
    }
}

/// Check that a value fits a leaf or input type (scalars, enums, inputs and
/// lists of those).
pub fn check_leaf(schema: &Schema, ty: &Type, v: &Value) -> Result<()> {
    if matches!(v, Value::Null) {
        if ty.nullable {
            return Ok(());
        }
        bail!("null is not allowed here");
    }
    match (&ty.kind, v) {
        (Kind::Scalar(s), v) => match (s, v) {
            (Scalar::Bool, Value::Bool(_))
            | (Scalar::I64, Value::Int(_))
            | (Scalar::U64, Value::UInt(_))
            | (Scalar::F32, Value::F32(_))
            | (Scalar::F64, Value::F64(_))
            | (Scalar::String, Value::Str(_))
            | (Scalar::Bytes, Value::Bytes(_)) => Ok(()),
            (Scalar::I32, Value::Int(n)) if i32::try_from(*n).is_ok() => Ok(()),
            (Scalar::U32, Value::UInt(n)) if u32::try_from(*n).is_ok() => Ok(()),
            _ => bail!("value {v:?} does not fit type {s:?}"),
        },
        (Kind::Enum(e), Value::Enum(id)) => {
            let def = &schema.enums[*e];
            if def.value_name(*id).is_none() {
                bail!("enum `{}` has no value with id {id}", def.name);
            }
            Ok(())
        }
        (Kind::List(item), Value::List(xs)) => xs.iter().try_for_each(|x| check_leaf(schema, item, x)),
        (Kind::Input(i), Value::Input(pairs)) => {
            let def = &schema.inputs[*i];
            let mut last = 0;
            for (id, v) in pairs {
                let Some(fd) = def.field(*id) else {
                    bail!("input `{}` has no field with id {id}", def.name);
                };
                if *id <= last {
                    bail!("fields of input `{}` must be in ascending id order, each at most once", def.name);
                }
                last = *id;
                check_leaf(schema, &fd.ty, v).map_err(|e| Error(format!("field `{}` of input `{}`: {e}", fd.name, def.name)))?;
            }
            for fd in &def.fields {
                if fd.is_required() && !pairs.iter().any(|(id, _)| *id == fd.id) {
                    bail!("input `{}` is missing required field `{}`", def.name, fd.name);
                }
            }
            Ok(())
        }
        (kind, v) => bail!("value {v:?} does not fit type {kind:?}"),
    }
}

/// Write a non-null scalar or enum.
pub(crate) fn write_scalar(w: &mut Writer, kind: &Kind, v: &Value) -> Result<()> {
    match (kind, v) {
        (Kind::Scalar(Scalar::Bool), Value::Bool(b)) => w.u8(*b as u8),
        (Kind::Scalar(Scalar::I32 | Scalar::I64), Value::Int(n)) => w.zigzag(*n),
        (Kind::Scalar(Scalar::U32 | Scalar::U64), Value::UInt(n)) => w.varint(*n),
        (Kind::Scalar(Scalar::F32), Value::F32(f)) => w.f32(*f),
        (Kind::Scalar(Scalar::F64), Value::F64(f)) => w.f64(*f),
        (Kind::Scalar(Scalar::String), Value::Str(s)) => w.bytes(s.as_bytes()),
        (Kind::Scalar(Scalar::Bytes), Value::Bytes(b)) => w.bytes(b),
        (Kind::Enum(_), Value::Enum(id)) => w.varint(*id as u64),
        _ => bail!("value {v:?} does not fit type {kind:?}"),
    }
    Ok(())
}

/// Read a non-null scalar or enum.
pub(crate) fn read_scalar(r: &mut Reader, kind: &Kind) -> Result<Value> {
    Ok(match kind {
        Kind::Scalar(Scalar::Bool) => match r.u8()? {
            0 => Value::Bool(false),
            1 => Value::Bool(true),
            n => bail!("invalid bool byte {n}"),
        },
        Kind::Scalar(Scalar::I32 | Scalar::I64) => Value::Int(r.zigzag()?),
        Kind::Scalar(Scalar::U32 | Scalar::U64) => Value::UInt(r.varint()?),
        Kind::Scalar(Scalar::F32) => Value::F32(r.f32()?),
        Kind::Scalar(Scalar::F64) => Value::F64(r.f64()?),
        Kind::Scalar(Scalar::String) => Value::Str(r.string()?),
        Kind::Scalar(Scalar::Bytes) => Value::Bytes(r.bytes()?.to_vec()),
        Kind::Enum(_) => Value::Enum(r.u32()?),
        _ => bail!("internal: {kind:?} is not a scalar"),
    })
}

/// Write an argument value. Nullable types get a presence byte.
pub(crate) fn write_leaf(schema: &Schema, w: &mut Writer, ty: &Type, v: &Value) -> Result<()> {
    if ty.nullable {
        if matches!(v, Value::Null) {
            w.u8(0);
            return Ok(());
        }
        w.u8(1);
    }
    match (&ty.kind, v) {
        (Kind::List(item), Value::List(xs)) => {
            w.varint(xs.len() as u64);
            xs.iter().try_for_each(|x| write_leaf(schema, w, item, x))
        }
        (Kind::Input(i), Value::Input(pairs)) => {
            let def = &schema.inputs[*i];
            w.varint(pairs.len() as u64);
            for (id, v) in pairs {
                let Some(fd) = def.field(*id) else {
                    bail!("input `{}` has no field with id {id}", def.name);
                };
                w.varint(*id as u64);
                write_leaf(schema, w, &fd.ty, v)?;
            }
            Ok(())
        }
        (kind, v) => write_scalar(w, kind, v),
    }
}

// Nesting needs no depth limit here: inputs cannot contain themselves, so the
// schema bounds how deep a value goes.
pub(crate) fn read_leaf(schema: &Schema, r: &mut Reader, ty: &Type) -> Result<Value> {
    if ty.nullable {
        match r.u8()? {
            0 => return Ok(Value::Null),
            1 => {}
            n => bail!("invalid presence byte {n}"),
        }
    }
    match &ty.kind {
        Kind::List(item) => {
            let n = r.count()?;
            (0..n).map(|_| read_leaf(schema, r, item)).collect::<Result<Vec<_>>>().map(Value::List)
        }
        Kind::Input(i) => {
            let def = &schema.inputs[*i];
            let n = r.count()?;
            let mut pairs = Vec::with_capacity(n);
            for _ in 0..n {
                let id = r.u32()?;
                let Some(fd) = def.field(id) else {
                    bail!("input `{}` has no field with id {id}", def.name);
                };
                pairs.push((id, read_leaf(schema, r, &fd.ty)?));
            }
            Ok(Value::Input(pairs))
        }
        kind => read_scalar(r, kind),
    }
}
