//! Executes wireql requests against a [`Resolver`].
//!
//! Execution is async and does not depend on a particular runtime. All
//! futures are `Send`, so a request can run on a multi-threaded executor.
//!
//! Most servers do not implement [`Resolver`] by hand: generated code provides
//! a typed `Resolvers` trait and adapts it to this one.

use std::any::Any;
use std::future::Future;
use std::pin::Pin;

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
/// Fields are resolved one after another, in selection order. Mutations
/// rely on that order.
pub async fn execute_request(schema: &Schema, resolver: &dyn Resolver, request: &Request) -> Response {
    let root = match request.op {
        Op::Query => schema.query,
        Op::Mutation => schema.mutation,
    };
    let Some(root) = root else {
        return Response::failure("the schema does not support this operation");
    };
    let mut run = Run { schema, resolver, errors: Vec::new(), path: Vec::new() };
    let data = run.object(root, &(), &request.selection).await.ok();
    Response { data, errors: run.errors }
}

/// Marker: a non-nullable value failed, so the failure moves up to the
/// nearest nullable parent. The error itself is already recorded.
struct Failed;

struct Run<'a> {
    schema: &'a Schema,
    resolver: &'a dyn Resolver,
    errors: Vec<FieldError>,
    path: Vec<u32>,
}

impl<'a> Run<'a> {
    fn fail<T>(&mut self, message: impl Into<String>) -> Result<T, Failed> {
        self.errors.push(FieldError { path: self.path.clone(), message: message.into() });
        Err(Failed)
    }

    // `object` and `complete` call each other, so they return boxed futures.
    fn object<'b>(
        &'b mut self,
        st: usize,
        parent: &'b (dyn Any + Send + Sync),
        sel: &'b [FieldSel],
    ) -> BoxFuture<'b, Result<Value, Failed>> {
        Box::pin(async move {
            let schema: &'a Schema = self.schema;
            let def = &schema.structs[st];
            let mut items = Vec::with_capacity(sel.len());
            for (i, f) in sel.iter().enumerate() {
                self.path.push(i as u32);
                let fd = def.field(f.id);
                let result = match fd {
                    Some(fd) => self.field(st, fd, parent, f).await,
                    None => self.fail(format!("`{}` has no field with id {}", def.name, f.id)),
                };
                self.path.pop();
                match result {
                    Ok(v) => items.push(v),
                    Err(Failed) if fd.is_some_and(|fd| fd.ty.nullable) => items.push(Value::Null),
                    Err(Failed) => return Err(Failed),
                }
            }
            Ok(Value::Object(items))
        })
    }

    async fn field(
        &mut self,
        st: usize,
        fd: &Field,
        parent: &(dyn Any + Send + Sync),
        f: &FieldSel,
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
            Ok(out) => self.complete(&fd.ty, &f.sub, out).await,
            Err(message) => self.fail(message),
        }
    }

    /// Turn a resolver's output into a response value, resolving nested selections.
    fn complete<'b>(&'b mut self, ty: &'b Type, sub: &'b Sub, out: Out) -> BoxFuture<'b, Result<Value, Failed>> {
        Box::pin(async move {
            if matches!(out, Out::Null | Out::Value(Value::Null)) {
                if ty.nullable {
                    return Ok(Value::Null);
                }
                return self.fail("resolver returned null for a non-nullable value");
            }
            match (&ty.kind, sub, out) {
                (_, Sub::None, Out::Value(v)) => match check_leaf(self.schema, ty, &v) {
                    Ok(()) => Ok(v),
                    Err(e) => self.fail(format!("resolver returned a value of the wrong type: {e}")),
                },
                (Kind::List(item), _, Out::List(outs)) => {
                    let mut xs = Vec::with_capacity(outs.len());
                    for (i, out) in outs.into_iter().enumerate() {
                        self.path.push(i as u32);
                        let result = self.complete(item, sub, out).await;
                        self.path.pop();
                        match result {
                            Ok(v) => xs.push(v),
                            Err(Failed) if item.nullable => xs.push(Value::Null),
                            Err(Failed) => return Err(Failed),
                        }
                    }
                    Ok(Value::List(xs))
                }
                (Kind::Struct(s), Sub::Object(sel), Out::Object(parent)) => {
                    self.object(*s, parent.as_ref(), sel).await
                }
                (Kind::Union(u), Sub::Union(variants), Out::Union(vid, parent)) => {
                    let schema: &'a Schema = self.schema;
                    let udef = &schema.unions[*u];
                    let Some(s) = udef.variant(vid) else {
                        return self
                            .fail(format!("resolver returned unknown variant {vid} of union `{}`", udef.name));
                    };
                    match variants.iter().find(|(id, _)| *id == vid) {
                        Some((_, sel)) => {
                            Ok(Value::Union(vid, Box::new(self.object(s, parent.as_ref(), sel).await?)))
                        }
                        // The client did not ask for this variant.
                        None => Ok(Value::Union(0, Box::new(Value::Null))),
                    }
                }
                _ => self.fail("resolver returned a value of the wrong shape"),
            }
        })
    }
}
