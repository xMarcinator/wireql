# Per-type resolvers with automatic plain fields

## Goal & Context

Today a server implements one generated `Resolvers` trait with a method for every field of every
struct, including fields that only return a property (`user_id`, `user_name`, ...). The user prefers
the Hot Chocolate style: resolvers are written per type, and a field that is just a property of the
backing value needs no resolver. The example backend should shrink to the resolvers that do work
(`User.posts`, `Post.author`, the root fields).

## Architecture & Data Models

- **Backing type:** the Rust value behind a schema struct (`UserRow` behind `User`). One backing type per schema struct per server, as today.
- **Context:** one user type shared by all resolvers of a request (database handle, loaders). Passed by reference.
- **Per-field traits:** the generated `server` module has, per schema struct, one trait per field plus one umbrella trait that requires all of them. The typed adapter requires the umbrella trait for every backing type, so a field with no resolver is a compile error that names the field.
- **Two ways to implement a field trait:** `#[derive(wireql::Object)]` on the backing struct implements it for every schema field that has a struct field of the same name; `#[wireql::resolvers]` on an `impl` block implements it for every method in the block.

## API Contracts

```rust
#[derive(Clone, wireql::Object)]
#[wireql(on = User)]                 // schema struct this value backs
struct UserRow { id: u64, name: String, email: Option<String>, role: Role }
// id, name, email, role now resolve by themselves. `posts` has no struct field, so:

#[wireql::resolvers(on = User, ctx = Backend)]
impl UserRow {
    async fn posts(&self, ctx: &Backend, first: u32) -> Result<Vec<PostRow>, String> { .. }
}

#[wireql::resolvers(on = Query, ctx = Backend)]
impl Backend {                        // root types: the context is `self`
    async fn user(&self, id: u64) -> Result<Option<UserRow>, String> { .. }
}

let bytes = server::execute_with(&backend, &request).await;   // new entry point
```

- A method's parameters are `&self`, optionally the context (the parameter whose type is `&<ctx>`), then the schema arguments matched by name.
- A struct field that matches no schema field is a compile error (it catches typos) unless marked `#[wireql(skip)]`; a struct field maps to a differently named schema field with `#[wireql(field = name)]`.
- A method in a `resolvers` block overrides nothing: a field implemented by both the derive and a method is a compile error (conflicting impls). `#[wireql(skip)]` on the struct field resolves it.

## Acceptance Criteria

- **R1:** The generated `server` module contains per-field traits, an umbrella trait per struct and `execute_with`, and a server written only against them answers the same requests byte-for-byte as the `Resolvers`-trait server. Errors: a backing type missing a field fails to compile and the message names struct and field.
- **R2:** `#[derive(wireql::Object)]` resolves every schema field that has a same-named struct field. Errors (compile time): type differs from the schema type; `on` missing or not a schema struct; `field = x` naming no schema field; field with required arguments or composite type mapped to a plain struct field of the wrong type.
- **R3:** `#[wireql::resolvers]` turns each async method into that field's resolver, with context and arguments injected. Errors (compile time): method name not a schema field; argument name not in the schema or wrong type; required-by-schema argument missing is allowed (unused); non-async method; return type not `Result<T, String>` with the field's type.
- **R4:** Field errors, null propagation, concurrency and batching behave as before: the existing round-trip tests pass against the per-type backend. No error surface beyond the existing tests.
- **R5:** The schema-first example uses the new style and has no resolver for plain fields; README documents the style. The `Resolvers` trait stays available and the code-first example keeps using it. No error surface.

## Early proof point

Task fn-2-per-type-resolvers-with-automatic-plain.1 validates the core approach (per-field traits give a usable missing-field compile error and an adapter with no runtime cost beyond today's). If it fails, re-evaluate before writing the two macros.

## Boundaries

- No field middleware (paging, filtering, authorization attributes).
- No generated DataLoaders; loaders stay hand-built fields of the context.
- No dependency-injection container: exactly one context type.
- The existing `Resolvers` trait is not removed.

## Decision Context

Per-field traits were chosen over one trait per struct with default methods because Rust cannot give a default body that reads a struct field, and over runtime registration because the project's rule is that schema mismatches fail at compile time. One context type instead of Hot Chocolate's per-parameter service injection keeps the macro free of a service registry.

## Quick commands

```bash
cargo test -p wireql-example && cargo run -q -p wireql-example
```
