# wireql

GraphQL-style field selection in a compact binary format, with a fully typed
Rust API. The name is a working title.

- **Schema first.** Types, fields and arguments carry stable numeric ids, as in protobuf.
- **Dynamic requests.** A client selects exactly the fields it wants; the server needs no advance knowledge of the request.
- **No names on the wire.** A request is a tree of field ids. A response has no tags at all: the request defines its layout.
- **No strings in code.** Requests are built from generated functions, so the editor completes them and the compiler checks them. The type of the decoded response follows from the selection.

```rust
let op = schema::query(query::user(
    1,
    (user::name(), user::role(), user::posts(post::title()).first(2)),
));

let bytes = op.encode()?;                       // 16 bytes
let response = server::execute(&backend, &bytes);
let reply = op.decode(&response)?;

// reply.data: Option<(String, Role, Vec<String>)>
```

## Crates

| Crate | Purpose |
|---|---|
| `wireql-schema` | Schema model and parser for `.wql` files |
| `wireql-core` | Wire format: values, request and response encoding |
| `wireql-client` | Typed selectors and `Operation` (encode request, decode response) |
| `wireql-server` | Executor: runs a decoded request against resolvers |
| `wireql-codegen` | Generates Rust from a schema, for use in `build.rs` |
| `wireql` | Facade re-exporting core, client and server (features `client`, `server`) |
| `example` | A small blog API, end to end |

None of them has external dependencies.

## Using it

`Cargo.toml`:

```toml
[dependencies]
wireql = { path = "crates/wireql" }

[build-dependencies]
wireql-codegen = { path = "crates/wireql-codegen" }
```

`build.rs`:

```rust
fn main() {
    wireql_codegen::compile("schema.wql").unwrap();
}
```

`src/lib.rs`:

```rust
pub mod schema {
    wireql::include_schema!("schema");
}
```

A client-only or server-only build can turn off the other half with
`wireql_codegen::Config::new().server(false).compile(..)` and the matching
`wireql` feature.

## Schema language

```
enum Role { 1: admin  2: member }

struct User {
  1: id    u64
  2: name  string
  3: email string?                    // ? = nullable; non-null is the default
  4: role  Role
  5: posts(1: first u32 = 10) [Post]  // argument with a default
}

struct Post { 1: id u64  2: title string  3: author User }

union SearchResult { 1: User  2: Post }

query {
  1: user(1: id u64) User?
  2: search(1: text string) [SearchResult]
}

mutation {
  1: createPost(1: authorId u64, 2: title string) Post
}
```

- Scalars: `bool i32 i64 u32 u64 f32 f64 string bytes`.
- Arguments are scalars, enums or lists of those. An argument is required unless it is nullable or has a default.
- Ids start at 1 and are unique within their struct, enum, union or argument list.

## Client API

For each struct the generator emits a module with one function per field.

| Schema | Rust | Decodes to |
|---|---|---|
| `name string` | `user::name()` | `String` |
| `email string?` | `user::email()` | `Option<String>` |
| `posts(first u32 = 10) [Post]` | `user::posts(sel).first(5)` | `Vec<Sel::Out>` |
| `user(id u64) User?` | `query::user(1, sel)` | `Option<Sel::Out>` |
| `search(..) [SearchResult]` | `query::search("x", search_result::on(user_sel, post_sel))` | `Vec<search_result::Out<..>>` |

- Required arguments are function parameters; optional ones are chained setters.
- Combine fields with tuples (up to 12): `(user::id(), user::name())` decodes to `(u64, String)`.
- `.map(..)` turns a tuple into your own struct.
- Selecting a field on the wrong struct, or passing a wrong argument type, does not compile.

## Server API

The generator emits a `server::Resolvers` trait with one associated type per
struct (the value that backs it) and one method per field:

```rust
impl Resolvers for Backend {
    type User = UserRow;
    type Post = PostRow;

    fn user_name(&self, parent: &UserRow) -> Result<String, String> { .. }
    fn user_posts(&self, parent: &UserRow, first: u32) -> Result<Vec<PostRow>, String> { .. }
    fn query_user(&self, id: u64) -> Result<Option<UserRow>, String> { .. }
}

let response: Vec<u8> = server::execute(&backend, &request_bytes);
```

Defaults are applied before a method is called. A method that returns `Err`
makes its field null and adds an entry to the response's error list; if the
field is non-nullable, the failure moves up to the nearest nullable parent.

## Wire format (version 1)

Integers are LEB128 varints; signed integers are zigzag-encoded first.
Floats are little-endian fixed width. Strings and bytes are length-prefixed.

### Request

```
Request   := version:u8 (=1)  op:u8 (0 query, 1 mutation)  Selection
Selection := count  Field*
Field     := fieldId  [Args]  [Selection | UnionSel]
Args      := count  (argId  Value)*          only if the field declares arguments
UnionSel  := count  (variantId  Selection)*  only if the field is a union
```

Whether `Args`, `Selection` or `UnionSel` follows a field id is known from the
schema, so there are no flag bytes. A nullable argument value starts with a
presence byte.

`user(id: 1) { name posts(first: 5) { title } }` is 15 bytes:

```
01 00  01  01 01 01 01  02  02  05 01 01 05  01  02
```

### Response

```
Response := 0x00 Object Errors     data, possibly with field errors
          | 0x01 Errors            the request failed as a whole
Object   := bitmap  Value*         values in selection order
List     := count  Item*           nullable items get a presence byte each
Union    := variantId  Object      0 = a variant the request did not select
Errors   := count  (pathLen  pathElem*  message)*
```

The bitmap has one bit per *nullable* selected field (LSB first, set = null).
An object with no nullable fields selected has no bitmap. Null values take no
further space.

`user(id: 2) { id name }` answers in 10 bytes:

```
00  00  02  05 4c 69 6e 75 73  00
```

### Evolving a schema

- Never reuse an id and never change a field's type.
- Adding fields, optional arguments, enum values and union variants is safe:
  old clients never select what they do not know, so a response never
  contains anything unexpected. Generated enums and union outputs have an
  `Unknown` case for values added later.
- Removing a field makes the server reject requests that select it.

### Limits enforced when decoding

- Selections nest at most 64 levels deep.
- A count can never exceed the bytes that remain, so hostile input cannot force large allocations.
- A request that decodes is valid for the schema: unknown ids, duplicate or missing arguments, wrong value types and empty selections are rejected.

## Not done yet

- Async resolvers and batching (the executor is synchronous and resolves field by field).
- Struct-typed arguments (input objects).
- Subscriptions and streamed responses.
- A parser for the text form of requests (printing exists, for logs).
- A derive macro for decoding straight into named structs.

## Try it

```bash
cargo test --workspace
```

```bash
cargo run -p wireql-example
```
