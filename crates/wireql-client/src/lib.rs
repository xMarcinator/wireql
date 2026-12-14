//! Type-safe request building for wireql.
//!
//! Generated code gives every schema field a small selector value. Selectors
//! are combined with tuples, and the type of the decoded response follows
//! from the selection:
//!
//! ```ignore
//! let op = schema::query(query::user(1, (user::name(), user::posts(post::title()))));
//! // op.decode(..) yields Option<(String, Vec<String>)>
//! ```
//!
//! No strings are involved: a field that does not exist, a wrong argument
//! type or a selection on the wrong struct is a compile error.

use std::marker::PhantomData;
use std::vec::IntoIter;

use wireql_core::{Error, FieldError, FieldSel, Op, Request, Response, Result, Schema, Sub, Value};

/// A set of fields selected on the schema struct `On`.
///
/// Implemented by generated field selectors, by tuples of field sets
/// (up to 12) and by [`Map`].
pub trait FieldSet<On> {
    /// The Rust type this selection decodes to.
    type Out;

    /// Append the selected fields to a request selection.
    fn push(&self, out: &mut Vec<FieldSel>);

    /// Take this selection's values from an object's values, in order.
    fn extract(&self, it: &mut IntoIter<Value>) -> Result<Self::Out>;

    /// Convert the decoded output, for example from a tuple into your own struct.
    fn map<F, T>(self, f: F) -> Map<Self, F>
    where
        Self: Sized,
        F: Fn(Self::Out) -> T,
    {
        Map { sel: self, f }
    }
}

/// A selection on the schema union `On`: one field set per variant.
pub trait UnionSelect<On> {
    type Out;
    fn sub(&self) -> Sub;
    fn read(&self, v: Value) -> Result<Self::Out>;
}

/// See [`FieldSet::map`].
pub struct Map<S, F> {
    sel: S,
    f: F,
}

impl<On, S, F, T> FieldSet<On> for Map<S, F>
where
    S: FieldSet<On>,
    F: Fn(S::Out) -> T,
{
    type Out = T;

    fn push(&self, out: &mut Vec<FieldSel>) {
        self.sel.push(out);
    }

    fn extract(&self, it: &mut IntoIter<Value>) -> Result<T> {
        self.sel.extract(it).map(&self.f)
    }
}

/// The empty selection. Useful for a union variant you only want to recognise.
impl<On> FieldSet<On> for () {
    type Out = ();
    fn push(&self, _: &mut Vec<FieldSel>) {}
    fn extract(&self, _: &mut IntoIter<Value>) -> Result<()> {
        Ok(())
    }
}

macro_rules! tuple_impl {
    ($($T:ident $i:tt),+) => {
        impl<On, $($T: FieldSet<On>),+> FieldSet<On> for ($($T,)+) {
            type Out = ($(<$T as FieldSet<On>>::Out,)+);

            fn push(&self, out: &mut Vec<FieldSel>) {
                $( FieldSet::<On>::push(&self.$i, out); )+
            }

            fn extract(&self, it: &mut IntoIter<Value>) -> Result<Self::Out> {
                Ok(($( FieldSet::<On>::extract(&self.$i, it)?, )+))
            }
        }
    };
}

tuple_impl!(A 0);
tuple_impl!(A 0, B 1);
tuple_impl!(A 0, B 1, C 2);
tuple_impl!(A 0, B 1, C 2, D 3);
tuple_impl!(A 0, B 1, C 2, D 3, E 4);
tuple_impl!(A 0, B 1, C 2, D 3, E 4, F 5);
tuple_impl!(A 0, B 1, C 2, D 3, E 4, F 5, G 6);
tuple_impl!(A 0, B 1, C 2, D 3, E 4, F 5, G 6, H 7);
tuple_impl!(A 0, B 1, C 2, D 3, E 4, F 5, G 6, H 7, I 8);
tuple_impl!(A 0, B 1, C 2, D 3, E 4, F 5, G 6, H 7, I 8, J 9);
tuple_impl!(A 0, B 1, C 2, D 3, E 4, F 5, G 6, H 7, I 8, J 9, K 10);
tuple_impl!(A 0, B 1, C 2, D 3, E 4, F 5, G 6, H 7, I 8, J 9, K 10, L 11);

// ---------------------------------------------------------------- named structs

/// A Rust struct that knows which fields of the schema struct `On` it is
/// made of, so it can be requested and decoded as a whole.
///
/// Implemented by `#[derive(Select)]` for your own structs, and by the
/// generated schema structs (which hold every plain field).
///
/// ```ignore
/// #[derive(wireql::Select)]
/// #[wireql(on = schema::User)]
/// struct UserCard {
///     name: String,
///     posts: Vec<schema::Post>,
/// }
///
/// let op = schema::query(query::user(1, UserCard::select()));
/// ```
pub trait Select<On>: Sized {
    /// Append this struct's fields to a request selection.
    fn push_fields(out: &mut Vec<FieldSel>);

    /// Build the struct from an object's values, in order.
    fn extract_fields(it: &mut IntoIter<Value>) -> Result<Self>;

    /// The selection that requests exactly this struct.
    fn select() -> Selected<Self> {
        Selected(PhantomData)
    }
}

/// The [`FieldSet`] for a [`Select`] struct. See [`Select::select`].
pub struct Selected<T>(PhantomData<fn() -> T>);

impl<On, T: Select<On>> FieldSet<On> for Selected<T> {
    type Out = T;

    fn push(&self, out: &mut Vec<FieldSel>) {
        T::push_fields(out);
    }

    fn extract(&self, it: &mut IntoIter<Value>) -> Result<T> {
        T::extract_fields(it)
    }
}

/// Used by `#[derive(Select)]`: a generated field selector implements this
/// for every Rust type `T` its field may be decoded as.
#[diagnostic::on_unimplemented(
    message = "this schema field cannot be derived as `{T}`",
    label = "the field type does not fit the schema field",
    note = "the Rust type must match the schema type (`T?` is `Option<T>`, `[T]` is `Vec<T>`), and a nested struct must implement `Select` for the schema struct",
    note = "fields with required arguments and union fields need an explicit selector: `#[wireql(with = ...)]`"
)]
pub trait FieldAs<On, T> {
    type Sel: FieldSet<On, Out = T>;
    fn sel() -> Self::Sel;
}

// ---------------------------------------------------------------- helpers for generated code

/// The request selection for a field set.
pub fn collect<On, S: FieldSet<On>>(sel: &S) -> Vec<FieldSel> {
    let mut out = Vec::new();
    sel.push(&mut out);
    out
}

/// The next value of an object.
pub fn next(it: &mut IntoIter<Value>) -> Result<Value> {
    it.next().ok_or_else(|| Error::new("response object has fewer values than were selected"))
}

/// Decode an object value with a field set.
pub fn read_object<On, S: FieldSet<On>>(sel: &S, v: Value) -> Result<S::Out> {
    let Value::Object(items) = v else {
        return Err(Error(format!("expected an object, found {v:?}")));
    };
    let mut it = items.into_iter();
    let out = sel.extract(&mut it)?;
    if it.next().is_some() {
        return Err(Error::new("response object has more values than were selected"));
    }
    Ok(out)
}

pub fn into_list(v: Value) -> Result<Vec<Value>> {
    match v {
        Value::List(xs) => Ok(xs),
        other => Err(Error(format!("expected a list, found {other:?}"))),
    }
}

pub fn into_union(v: Value) -> Result<(u32, Value)> {
    match v {
        Value::Union(id, inner) => Ok((id, *inner)),
        other => Err(Error(format!("expected a union, found {other:?}"))),
    }
}

/// Set an argument, replacing an earlier value for the same id.
pub fn set_arg(args: &mut Vec<(u32, Value)>, id: u32, v: Value) {
    match args.iter_mut().find(|(i, _)| *i == id) {
        Some(slot) => slot.1 = v,
        None => args.push((id, v)),
    }
}

// ---------------------------------------------------------------- operations

/// A decoded response: the typed data plus any field errors. A field that
/// failed on the server is `None` in `data` and has an entry in `errors`.
#[derive(Debug, Clone, PartialEq)]
pub struct Reply<T> {
    pub data: T,
    pub errors: Vec<FieldError>,
}

/// A typed query, mutation or subscription, ready to encode. Keep it around to decode the
/// response: the response layout is defined by the request.
pub struct Operation<On, S> {
    schema: &'static Schema,
    op: Op,
    sel: S,
    _on: PhantomData<fn() -> On>,
}

impl<On, S: FieldSet<On>> Operation<On, S> {
    pub fn new(schema: &'static Schema, op: Op, sel: S) -> Self {
        Operation { schema, op, sel, _on: PhantomData }
    }

    /// The untyped request tree.
    pub fn request(&self) -> Request {
        Request { op: self.op, selection: collect::<On, S>(&self.sel) }
    }

    /// The request as bytes, ready to send.
    pub fn encode(&self) -> Result<Vec<u8>> {
        self.request().encode(self.schema)
    }

    /// A human-readable form of the request, for logs.
    pub fn to_text(&self) -> Result<String> {
        self.request().to_text(self.schema)
    }

    /// Decode the server's response to this operation.
    pub fn decode(&self, bytes: &[u8]) -> Result<Reply<S::Out>> {
        let response = Response::decode(self.schema, &self.request(), bytes)?;
        match response.data {
            Some(data) => Ok(Reply { data: read_object::<On, S>(&self.sel, data)?, errors: response.errors }),
            None => {
                let messages: Vec<&str> = response.errors.iter().map(|e| e.message.as_str()).collect();
                Err(Error(format!("request failed: {}", messages.join("; "))))
            }
        }
    }
}
