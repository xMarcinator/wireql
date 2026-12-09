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
let response = server::execute(&backend, &bytes).await;
let reply = op.decode(&response)?;

// reply.data: Option<(String, Role, Vec<String>)>
```

Or decode straight into a named struct:

```rust
#[derive(wireql::Select)]
#[wireql(on = schema::User)]
struct UserCard {
    name: String,
    email: Option<String>,
    posts: Vec<schema::Post>,
}

let op = schema::query(query::user(1, UserCard::select()));
// reply.data: Option<UserCard>
```

## Crates

| Crate | Purpose |
|---|---|
| `wireql-schema` | Schema model and parser for `.wql` files |
| `wireql-core` | Wire format: values, request and response encoding |
| `wireql-client` | Typed selectors and `Operation` (encode request, decode response) |
| `wireql-server` | Executor: runs a decoded request against resolvers, concurrently |
| `wireql-loader` | Batches the lookups that nested resolvers make |
| `wireql-codegen` | Generates Rust from a schema, for use in `build.rs` |
| `wireql-macros` | `#[derive(Select)]` and `#[wireql::schema]` (schema defined in Rust) |
| `wireql` | Facade re-exporting core, client and server (features `client`, `server`) |
| `example` | A small blog API from a `.wql` file |
| `example-code-first` | The same API defined in Rust: an `api` package and an `app` using it |

External dependencies: `wireql-macros` uses `syn`, `quote` and `proc-macro2`; `wireql-server` and `wireql-loader` use `futures-util`. No crate depends on a runtime; the examples and tests use `tokio`.

## Defining a schema

There are two ways. Both produce the same generated API and the same bytes.

### In Rust (code first)

The Rust definition is the schema. Put it in its own crate and let both the
client and the server depend on that crate:

```rust
// blog-api/src/lib.rs
#[wireql::schema]
pub mod api {
    pub enum Role {
        #[id(1)] Admin,
        #[id(2)] Member,
    }

    pub struct User {
        #[id(1)] id: u64,
        #[id(2)] name: String,
        #[id(3)] email: Option<String>,           // nullable
        #[id(4)] role: Role,
        // A field with arguments is written as a function type.
        #[id(5)] posts: fn(#[id(1)] #[default(10)] first: u32) -> Vec<Post>,
    }

    pub struct Post {
        #[id(1)] id: u64,
        #[id(2)] title: String,
        #[id(3)] author: User,
    }

    // An enum whose variants hold structs is a union.
    pub enum SearchResult {
        #[id(1)] User(User),
        #[id(2)] Post(Post),
    }

    // `Query` and `Mutation` are the roots.
    pub struct Query {
        #[id(1)] user: fn(#[id(1)] id: u64) -> Option<User>,
        #[id(2)] search: fn(#[id(1)] text: String) -> Vec<SearchResult>,
    }
}
```

- The only dependency is `wireql`; there is no build script.
- The macro replaces the module with the generated API: `api::user::name()`, `api::User`, `api::query(..)`, `api::server::Resolvers`.
- Every field, argument and variant needs `#[id(n)]`. The id is what goes on the wire, so never change or reuse one. A missing or duplicate id is a compile error.
- Types: `bool`, `i32`, `i64`, `u32`, `u64`, `f32`, `f64`, `String`, `Vec<u8>` (bytes), `Option<T>`, `Vec<T>` and the module's own types.

Exporting a schema file is a separate, optional step. The generated
`api::SCHEMA_SOURCE` holds the schema in `.wql` form. The example checks one
in and has a test that fails when it drifts from the code
([example-code-first/api/tests/schema_file.rs](example-code-first/api/tests/schema_file.rs)),
which gives every API change a reviewable diff.

### In a `.wql` file (schema first)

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

## Schema language (`.wql`)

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

## Named structs

### Generated schema structs

Each schema struct is also a Rust struct holding all its plain fields
(scalars, enums and lists of those that need no arguments):

```rust
let op = schema::query(query::user(1, schema::User::select()));
// reply.data: Option<schema::User>   { id, name, email, role }
```

Nested fields such as `User.posts` are left out, because types can refer to
each other in a cycle. Select them next to the struct, or use a derive.

### `#[derive(Select)]`

```rust
#[derive(wireql::Select)]
#[wireql(on = schema::User)]
struct Profile {
    name: String,                              // schema field `name`
    email: Option<String>,                     // `string?`
    #[wireql(field = posts, args(first = 3))]  // other field name, optional arguments
    latest: Vec<PostSummary>,                  // nested struct with its own derive
    #[wireql(with = user::posts(post::id()))]  // any selector expression
    post_ids: Vec<u64>,
}
```

- `Profile::select()` is a selection like any other, so it nests anywhere a tuple does.
- Deriving on `schema::Query` makes a struct that is a whole request: `schema::query(Dashboard::select())`.
- Everything is checked at compile time. An unknown field name, a type that differs from the schema (`String` for a `string?` field, say) or a nested struct for the wrong schema struct is an error pointing at the field.
- Fields with required arguments and union fields need `with`.

## Server API

The generator emits a `server::Resolvers` trait with one associated type per
struct (the value that backs it) and one async method per field:

```rust
impl Resolvers for Backend {
    type User = UserRow;
    type Post = PostRow;

    async fn user_name(&self, parent: &UserRow) -> Result<String, String> { .. }
    async fn user_posts(&self, parent: &UserRow, first: u32) -> Result<Vec<PostRow>, String> { .. }
    async fn query_user(&self, id: u64) -> Result<Option<UserRow>, String> { .. }
}

let response: Vec<u8> = server::execute(&backend, &request_bytes).await;
```

- Execution does not depend on a runtime; use tokio or any other.
- All futures are `Send`, so `execute` can run inside `tokio::spawn` or an axum handler. In return, the resolver type and the values behind structs must be `Send + Sync`.
- Defaults are applied before a method is called.
- A method that returns `Err` makes its field null and adds an entry to the response's error list; if the field is non-nullable, the failure moves up to the nearest nullable parent.
- Sibling fields and list items are resolved concurrently. The root fields of a mutation are the exception: they run one after another, in selection order.

## Batching nested lookups

A query such as `users { posts { author { name } } }` would normally ask the
database for posts once per user and for an author once per post. Because
fields are resolved concurrently, a `Loader` can collect those lookups and
make one call per level:

```rust
let posts_by_author = Loader::new(move |author_ids: Vec<u64>| {
    let db = db.clone();
    async move {
        // one query: SELECT .. WHERE author_id IN (..)
        db.posts_for_authors(&author_ids).await       // HashMap<u64, Vec<PostRow>>
    }
});

// in the resolver for User.posts
async fn user_posts(&self, parent: &UserRow, first: u32) -> Result<Vec<PostRow>, String> {
    let posts = self.posts_by_author.load(parent.id).await?.unwrap_or_default();
    Ok(posts.into_iter().take(first as usize).collect())
}
```

A batch is sent as soon as one of these holds:

| Trigger | Meaning | Setting |
|---|---|---|
| Idle | No new key arrived since the waiting resolvers were last polled, so everything that can join has joined | always on |
| Limit | The batch holds the maximum number of keys | `.max_batch(n)`, default 1000 |
| Timeout | The batch has been open this long while keys keep arriving | `.max_wait(d)`, default 10 ms |

- The idle check needs no timer: a resolver waiting on a batch yields once, which lets every other ready resolver add its key first. A lone `load` costs one extra poll, not a delay.
- Keys are deduplicated within a batch. A key the batch function leaves out comes back as `None`.
- Nothing is cached between batches.
- Resolvers in different branches of a request share a batch when they use the same loader.
- A resolver that awaits something else before calling `load` (another I/O call, say) joins whichever batch is open when it gets there, so its keys may land in a later batch.

With 500 users in the example, the nested query above makes 2 batched lookups instead of 1,500 single ones.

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

- Caching in loaders, and a time-based idle window for resolvers whose keys arrive after other I/O.
- Struct-typed arguments (input objects).
- Subscriptions and streamed responses.
- A parser for the text form of requests (printing exists, for logs).

## Try it

```bash
cargo test --workspace
```

```bash
cargo run -p wireql-example
```

```bash
cargo run -p blog-app
```
