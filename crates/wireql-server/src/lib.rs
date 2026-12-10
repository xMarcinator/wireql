//! Executes wireql requests against a [`Resolver`].
//!
//! Execution is async and does not depend on a particular runtime. All
//! futures are `Send`, so a request can run on a multi-threaded executor.
//! Fields are resolved concurrently; pair that with `wireql-loader` to batch
//! the lookups nested resolvers make.
//!
//! Most servers do not implement [`Resolver`] by hand: generated code provides
//! a typed `Resolvers` trait and adapts it to this one.

use std::any::Any;
use std::future::Future;
use std::pin::Pin;
use std::sync::Mutex;

use futures_util::future::join_all;
use wireql_core::schema::{Field, Kind, Type};
use wireql_core::{check_leaf, literal_value, FieldError, FieldSel, Op, Request, Response, Schema, Sub, Value};

/// A boxed, `Send` future.
pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// The value behind a schema struct, as returned by a resolver.
pub type Object = Box<dyn Any + Send + Sync>;

/// What a resolver returns for one field.
pub enum Out {
    Null,
    /// A scalar, an enum, or a list of those.
    Value(Value),
    List(Vec<Out>),
    /// A struct. The boxed value is handed back as `parent` when the fields
    /// selected on it are resolved.
    Object(Object),
    /// A union: the variant id and the struct value.
    Union(u32, Object),
}

pub trait Resolver: Sync {
    /// Resolve one field.
    ///
    /// * `struct_index` – index of the struct in `Schema::structs`.
    /// * `parent` – the value returned for the enclosing object; `()` at the root.
    /// * `args` – one value per declared argument, in schema order, with
    ///   defaults already applied.
    fn resolve<'a>(
        &'a self,
        struct_index: usize,
        field_id: u32,
        parent: &'a (dyn Any + Send + Sync),
        args: Vec<Value>,
    ) -> BoxFuture<'a, Result<Out, String>>;
}

/// Describes one field of a schema struct to the per-type resolver API.
/// Generated code implements it on the schema struct, once per field.
///
/// `C` is the context type. `NAME` identifies the field: a hash of its name,
/// which the macros and the code generator compute the same way.
#[diagnostic::on_unimplemented(
    message = "schema struct `{Self}` has no field with this name",
    label = "not a field of `{Self}`",
    note = "or `{C}` does not implement the generated `server::Types` trait"
)]
pub trait FieldSpec<C, const NAME: u64> {
    /// The field's arguments: a generated struct with one member per
    /// argument, or `()`.
    type Args: Send;
    /// What a resolver for the field returns.
    type Out;
}

/// A resolver for one field of schema struct `S`, on the Rust value behind
/// that struct.
///
/// Implemented by `#[derive(wireql::Object)]` for fields that are plain
/// members of the value, and by `#[wireql::resolvers]` for methods.
#[diagnostic::on_unimplemented(
    message = "`{Self}` is missing a resolver for a field of schema struct `{S}`",
    label = "a field of `{S}` has no resolver here",
    note = "the field is named in the `required for .. to implement` note below",
    note = "give the struct a member of that name and `#[derive(wireql::Object)]`, or write a method of that name in a `#[wireql::resolvers]` block",
    note = "a member whose type differs from the schema type does not count"
)]
pub trait ResolveField<S: FieldSpec<C, NAME>, C, const NAME: u64>: Send + Sync + 'static {
    fn resolve(&self, ctx: &C, args: S::Args) -> impl Future<Output = Result<S::Out, String>> + Send;
}

/// Whether the schema struct has a field of that name.
#[doc(hidden)]
#[diagnostic::on_unimplemented(
    message = "schema struct `{Self}` has no field with this name",
    label = "not a field of `{Self}`"
)]
pub trait NamedField<const NAME: u64> {}

/// Whether a plain struct member of type `T` can back the field.
#[doc(hidden)]
#[diagnostic::on_unimplemented(
    message = "a member of type `{T}` cannot back this field of `{Self}`",
    label = "the type does not match the schema type",
    note = "the Rust type must match the schema type (`T?` is `Option<T>`, `[T]` is `Vec<T>`)"
)]
pub trait PlainAs<T, const NAME: u64> {}

/// Decode a request, run it and encode the response. Never fails: problems
/// are reported inside the response.
pub async fn execute(schema: &Schema, resolver: &dyn Resolver, request: &[u8]) -> Vec<u8> {
    let request = match Request::decode(schema, request) {
        Ok(r) => r,
        Err(e) => return Response::failure(format!("invalid request: {e}")).encode_failure(),
    };
    let response = execute_request(schema, resolver, &request).await;
    response
        .encode(schema, &request)
        .unwrap_or_else(|e| Response::failure(format!("internal error: {e}")).encode_failure())
}

/// Run an already decoded (and therefore valid) request.
///
/// Sibling fields and the items of a list are resolved concurrently, so
/// resolvers that share a batching loader end up in the same batch. The root
/// fields of a mutation are the exception: they run one after another, in
/// selection order.
pub async fn execute_request(schema: &Schema, resolver: &dyn Resolver, request: &Request) -> Response {
    let (root, serial) = match request.op {
        Op::Query => (schema.query, false),
        Op::Mutation => (schema.mutation, true),
    };
    let Some(root) = root else {
        return Response::failure("the schema does not support this operation");
    };
    let run = Run { schema, resolver, errors: Mutex::new(Vec::new()) };
    let data = run.object(root, &(), &request.selection, None, serial).await.ok();
    let mut errors = run.errors.into_inner().unwrap_or_else(|e| e.into_inner());
    // Resolution order is not fixed, so sort for a stable response.
    errors.sort_by(|a, b| a.path.cmp(&b.path));
    Response { data, errors }
}

/// Marker: a non-nullable value failed, so the failure moves up to the
/// nearest nullable parent. The error itself is already recorded.
struct Failed;

/// Where in the response a value belongs: a linked list up to the root, so
/// concurrent branches need no shared, mutable path.
#[derive(Clone, Copy)]
struct Path<'p> {
    parent: Option<&'p Path<'p>>,
    segment: u32,
}

fn path_to_vec(path: Option<&Path>) -> Vec<u32> {
    let mut out = Vec::new();
    let mut next = path;
    while let Some(p) = next {
        out.push(p.segment);
        next = p.parent;
    }
    out.reverse();
    out
}

struct Run<'a> {
    schema: &'a Schema,
    resolver: &'a dyn Resolver,
    errors: Mutex<Vec<FieldError>>,
}

impl<'a> Run<'a> {
    fn fail<T>(&self, path: Option<&Path>, message: impl Into<String>) -> Result<T, Failed> {
        let error = FieldError { path: path_to_vec(path), message: message.into() };
        self.errors.lock().unwrap_or_else(|e| e.into_inner()).push(error);
        Err(Failed)
    }

    // `object` and `complete` call each other, so they return boxed futures.
    fn object<'b>(
        &'b self,
        st: usize,
        parent: &'b (dyn Any + Send + Sync),
        sel: &'b [FieldSel],
        path: Option<&'b Path<'b>>,
        serial: bool,
    ) -> BoxFuture<'b, Result<Value, Failed>> {
        Box::pin(async move {
            let def = &self.schema.structs[st];
            let fields = sel.iter().enumerate().map(|(i, f)| async move {
                let here = Path { parent: path, segment: i as u32 };
                match def.field(f.id) {
                    Some(fd) => self.field(st, fd, parent, f, &here).await,
                    None => self.fail(Some(&here), format!("`{}` has no field with id {}", def.name, f.id)),
                }
            });
            let results = if serial {
                let mut results = Vec::with_capacity(sel.len());
                for field in fields {
                    results.push(field.await);
                }
                results
            } else {
                join_all(fields).await
            };

            let mut items = Vec::with_capacity(sel.len());
            for (f, result) in sel.iter().zip(results) {
                match result {
                    Ok(v) => items.push(v),
                    Err(Failed) if def.field(f.id).is_some_and(|fd| fd.ty.nullable) => items.push(Value::Null),
                    Err(Failed) => return Err(Failed),
                }
            }
            Ok(Value::Object(items))
        })
    }

    async fn field(
        &self,
        st: usize,
        fd: &Field,
        parent: &(dyn Any + Send + Sync),
        f: &FieldSel,
        path: &Path<'_>,
    ) -> Result<Value, Failed> {
        let args = fd
            .args
            .iter()
            .map(|ad| match (f.args.iter().find(|(id, _)| *id == ad.id), &ad.default) {
                (Some((_, v)), _) => v.clone(),
                (None, Some(lit)) => literal_value(lit, &ad.ty),
                (None, None) => Value::Null,
            })
            .collect();
        match self.resolver.resolve(st, fd.id, parent, args).await {
            Ok(out) => self.complete(&fd.ty, &f.sub, out, path).await,
            Err(message) => self.fail(Some(path), message),
        }
    }

    /// Turn a resolver's output into a response value, resolving nested selections.
    fn complete<'b>(
        &'b self,
        ty: &'b Type,
        sub: &'b Sub,
        out: Out,
        path: &'b Path<'b>,
    ) -> BoxFuture<'b, Result<Value, Failed>> {
        Box::pin(async move {
            if matches!(out, Out::Null | Out::Value(Value::Null)) {
                if ty.nullable {
                    return Ok(Value::Null);
                }
                return self.fail(Some(path), "resolver returned null for a non-nullable value");
            }
            match (&ty.kind, sub, out) {
                (_, Sub::None, Out::Value(v)) => match check_leaf(self.schema, ty, &v) {
                    Ok(()) => Ok(v),
                    Err(e) => self.fail(Some(path), format!("resolver returned a value of the wrong type: {e}")),
                },
                (Kind::List(item), _, Out::List(outs)) => {
                    let results = join_all(outs.into_iter().enumerate().map(|(i, out)| async move {
                        let here = Path { parent: Some(path), segment: i as u32 };
                        self.complete(item, sub, out, &here).await
                    }))
                    .await;
                    let mut xs = Vec::with_capacity(results.len());
                    for result in results {
                        match result {
                            Ok(v) => xs.push(v),
                            Err(Failed) if item.nullable => xs.push(Value::Null),
                            Err(Failed) => return Err(Failed),
                        }
                    }
                    Ok(Value::List(xs))
                }
                (Kind::Struct(s), Sub::Object(sel), Out::Object(parent)) => {
                    self.object(*s, parent.as_ref(), sel, Some(path), false).await
                }
                (Kind::Union(u), Sub::Union(variants), Out::Union(vid, parent)) => {
                    let udef = &self.schema.unions[*u];
                    let Some(s) = udef.variant(vid) else {
                        return self.fail(
                            Some(path),
                            format!("resolver returned unknown variant {vid} of union `{}`", udef.name),
                        );
                    };
                    match variants.iter().find(|(id, _)| *id == vid) {
                        Some((_, sel)) => Ok(Value::Union(
                            vid,
                            Box::new(self.object(s, parent.as_ref(), sel, Some(path), false).await?),
                        )),
                        // The client did not ask for this variant.
                        None => Ok(Value::Union(0, Box::new(Value::Null))),
                    }
                }
                _ => self.fail(Some(path), "resolver returned a value of the wrong shape"),
            }
        })
    }
}
