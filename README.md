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
let response = server::execute_with(&backend, &bytes).await;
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
| `wireql-http` | HTTP transport: an axum router and a reqwest client, plus a WebSocket for subscriptions and everything else |
| `wireql-lsp` | Language server for `.wql` files |
| `wireql-codegen` | Generates Rust from a schema, for use in `build.rs` |
| `wireql-macros` | `#[derive(Select)]`, `#[derive(Object)]`, `#[wireql::resolvers]` and `#[wireql::schema]` (schema defined in Rust) |
| `wireql` | Facade re-exporting core, client and server (features `client`, `server`) |
| `example` | A small blog API from a `.wql` file |
| `example-code-first` | The same API defined in Rust: an `api` package and an `app` using it |

External dependencies: `wireql-macros` uses `syn`, `quote` and `proc-macro2`; `wireql-server` and `wireql-loader` use `futures-util`. `wireql-http` uses `axum` and `reqwest` and is the only crate tied to a runtime (tokio); the examples and tests use `tokio` too.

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

    // `Query`, `Mutation` and `Subscription` are the roots.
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

input NewPost {                       // a struct that is sent as an argument
  1: authorId u64
  2: title    string
  3: body     string = ""
  4: tags     [string]?
}

mutation {
  1: createPost(1: post NewPost) Post
}

subscription {                        // each field is a stream of its type
  1: postCreated(1: authorId u64?) Post
}
```

- Scalars: `bool i32 i64 u32 u64 f32 f64 string bytes`.
- Arguments are scalars, enums, inputs or lists of those. An argument is required unless it is nullable or has a default.
- An `input` has numbered fields with the same rules as arguments. Inputs can hold other inputs and lists of them, but not themselves, and not structs or unions. An input is only an argument type, never a field type.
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
| `createPost(post NewPost) Post` | `mutation::create_post(NewPost::new(1, "Hi").body("text"), sel)` | `Sel::Out` |
| `postCreated(authorId u64?) Post` | `subscription::post_created(sel).author_id(Some(2))` | `Sel::Out`, once per event |

- Required arguments are function parameters; optional ones are chained setters.
- An input is a generated struct, the same one the server's resolver receives: required fields go into `new`, optional ones are setters, and all fields are public.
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

Resolvers are written per type. You pick the Rust value behind each schema
struct, and only write code for the fields that need it.

```rust
// Members resolve the schema fields of the same name. Nothing to write for them.
#[derive(Clone, wireql::Object)]
#[wireql(on = schema::User)]
pub struct UserRow {
    pub id: u64,
    pub name: String,
    pub role: Role,
    #[wireql(skip)]                 // not a schema field, or resolved by a method below
    pub email: Option<String>,
}

// Fields that take work are methods.
#[wireql::resolvers(on = schema::User, ctx = Backend)]
impl UserRow {
    async fn email(&self) -> Result<Option<String>, String> { .. }

    async fn posts(&self, ctx: &Backend, first: u32) -> Result<Vec<PostRow>, String> {
        let posts = ctx.posts_by_author.load(self.id).await?.unwrap_or_default();
        Ok(posts.into_iter().take(first as usize).collect())
    }
}

// The context is one type of yours, shared by all resolvers of a request:
// database handles, loaders. It names the value behind each struct ..
impl server::Types for Backend {
    type User = UserRow;
    type Post = PostRow;
}

// .. and resolves the root fields itself.
#[wireql::resolvers(on = schema::Query, ctx = Backend)]
impl Backend {
    async fn user(&self, id: u64) -> Result<Option<UserRow>, String> { .. }
}

let response: Vec<u8> = server::execute_with(&backend, &request_bytes).await;
```

A method takes `&self`, optionally the context (its one reference parameter)
and any of the field's arguments, by name. A union value is
`server::SearchResultOf::<Backend>::User(row)`.

All of it is checked when the server compiles:

| Mistake | Error |
|---|---|
| a schema field has neither a member nor a method | at `type User = UserRow`, naming the field |
| a member or method names no schema field | at that member or method |
| a member's type differs from the schema type | at the member's type |
| a method's return type differs from the field's type | at the return type |
| an argument the schema does not have, or of another type | at the argument |

### Subscriptions

A field of the `subscription` root is a stream. Its resolver returns
`wireql::EventStream<T>`, where `T` is what a query field of the same type
would return; `wireql::events(..)` boxes any `Send + 'static` stream of
`Result<T, String>`:

```rust
#[wireql::resolvers(on = schema::Subscription, ctx = Backend)]
impl Backend {
    async fn post_created(&self, author_id: Option<u64>) -> Result<EventStream<PostRow>, String> {
        let created = self.created.subscribe(); // a tokio broadcast channel, for example
        Ok(wireql::events(stream::unfold(created, |mut created| async move {
            created.recv().await.ok().map(|post| (Ok(post), created))
        })))
    }
}
```

`server::subscribe_with(Arc<ctx>, request)` runs it and gives a stream of
encoded responses, one per event:

- A subscription selects exactly one root field. Every event is a normal response to that request, so the client decodes each with the same typed operation.
- Each event is completed like a query result: nested fields (`Post.author`) are resolved per event, through the same resolvers and loaders.
- An event that fails gives a response with errors, and the stream goes on. A subscription that cannot start gives one failure response. The stream ends when the events end; dropping it drops the event stream.
- Any other request gets its one response from `subscribe_with` too. `execute_with` refuses a subscription.
- With the single-trait style the method returns the same `EventStream` and the entry point is `server::subscribe`. Without generated code: `wireql::subscribe(schema, resolver, request)` and `Out::Stream`.

### One trait for everything

The generator also emits `server::Resolvers`: a single trait with one async
method per field (`user_name`, `user_posts`, `query_user`, ..), run with
`server::execute`. It needs a method for plain fields too, so prefer the
per-type style; the trait remains for servers that want everything in one
place. `example-code-first/app` uses it.

### Execution

- Execution does not depend on a runtime; use tokio or any other.
- All futures are `Send`, so `execute` can run inside `tokio::spawn` or an axum handler. In return, the resolver type and the values behind structs must be `Send + Sync`.
- Defaults are applied before a resolver is called.
- A resolver that returns `Err` makes its field null and adds an entry to the response's error list; if the field is non-nullable, the failure moves up to the nearest nullable parent.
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
async fn posts(&self, ctx: &Backend, first: u32) -> Result<Vec<PostRow>, String> {
    let posts = ctx.posts_by_author.load(self.id).await?.unwrap_or_default();
    Ok(posts.into_iter().take(first as usize).collect())
}
```

A batch is sent as soon as one of these holds:

| Trigger | Meaning | Setting |
|---|---|---|
| Idle | No new key arrived since the waiting resolvers were last polled, so everything that can join has joined | default |
| Idle window | No key arrived for this long | `.idle(d)`, replaces the check above |
| Limit | The batch holds the maximum number of keys | `.max_batch(n)`, default 1000 |
| Timeout | The batch has been open this long while keys keep arriving | `.max_wait(d)`, default 10 ms |

- The idle check needs no timer: a resolver waiting on a batch yields once, which lets every other ready resolver add its key first. A lone `load` costs one extra poll, not a delay.
- Keys are deduplicated within a batch. A key the batch function leaves out comes back as `None`.
- Resolvers in different branches of a request share a batch when they use the same loader.
- A resolver that awaits something else before calling `load` (another I/O call, say) joins whichever batch is open when it gets there, so its keys may land in a later batch. `.idle(Duration::from_millis(1))` keeps a batch open until no key has arrived for that long, which catches them. The cost: every batch waits that long, and the waiting resolvers keep the executor busy meanwhile, since the loader has no timer. `max_wait` still bounds the total.

### Caching

By default nothing is remembered between batches. `.cached()` makes a loader
remember every key it has loaded, including keys that turned out to be
missing; a failed batch is not remembered. A key is then fetched once, even
when it is asked for again while its batch is still running.

```rust
let user_by_id = Loader::new(fetch_users).cached();
user_by_id.prime(user.id, user.clone());   // already have it: skip the fetch
user_by_id.clear(&id);                     // changed it: fetch again next time
user_by_id.clear_all();
```

The cache has no expiry or size limit: it lives as long as the loader. Build
cached loaders per request (in the context you pass to `execute_with`), so a
request sees one consistent value per key and nothing outlives it.

With 500 users in the example, the nested query above makes 2 batched lookups instead of 1,500 single ones.

## Editor support

For schema-first work there is a language server (`wireql-lsp`: errors as you
type, completion of types and the next free id, hover, go to definition), a
VS Code extension that uses it and adds highlighting, and a tree-sitter
grammar for other editors. See [editors/README.md](editors/README.md).

`wireql_schema::syntax::analyze` is what the server is built on: the schema
or its first error with a source range, plus an outline of declarations and
type references.

## HTTP transport

`wireql-http` carries requests over HTTP. It is separate from the other
crates, which only deal in bytes and work with any transport.

```
POST /wireql
Content-Type: application/wireql

<request bytes>
```

```rust
// Server: any function from request bytes to response bytes becomes a router.
let backend = Arc::new(Backend::new());
let app = wireql_http::router(move |request: Vec<u8>| {
    let backend = backend.clone();
    async move { server::execute_with(&*backend, &request).await }
});
axum::serve(listener, app).await?;

// Client: typed operation in, typed reply out.
let client = wireql_http::Client::new("http://127.0.0.1:4000/wireql");
let reply = client.send(&schema::query(query::user(1, user::name()))).await?;
```

HTTP statuses describe the transport only:

| Status | When |
|---|---|
| 200 | the handler ran. A request wireql rejects is still 200: the failure is in the body |
| 405 | the method is not POST |
| 413 | the body exceeds the limit: 1 MiB, or what `router_with_limit` / `Endpoint::body_limit` was given |
| 415 | the content type is not `application/wireql` |

`Client::send` keeps the failures apart: `Error::Connect` (server
unreachable), `Error::Status(code)`, `Error::Body` (not a wireql response) and
`Error::Request` (the server ran the request and it failed as a whole). Field
errors are not failures: they arrive in `reply.errors` next to the data.

### WebSocket: subscriptions, and anything else

Subscriptions never use a long-running HTTP response. They go over a
WebSocket on the same path, and one socket is all a client needs: it carries
any number of subscriptions, queries and mutations at the same time.

```rust
let app = wireql_http::Endpoint::new(handler)   // POST, as above
    .socket(move |request: Vec<u8>| server::subscribe_with(backend.clone(), &request))
    .router();

let socket = client.connect().await?;            // ws://127.0.0.1:4000/wireql
let watch = schema::subscription(subscription::post_created(post::title()));
let mut created = socket.subscribe(&watch)?;
let reply = socket.send(&schema::mutation(mutation::create_post(new, post::id()))).await?;
while let Some(event) = created.next().await {
    println!("{}", event?.data);
}
```

- `Socket` is cheap to clone and its clones share the connection. `socket.send` is `client.send` over the socket; `socket.subscribe` starts a stream of replies.
- Dropping a `Subscription` stops it on the server and leaves the socket open. The socket closes when it, its clones and its subscriptions are all dropped.
- `client.subscribe(&op)` is the short form for one subscription on a socket of its own.
- Operations run independently, so replies arrive as they are ready. Mutations sent on a socket are not ordered among themselves; wait for one reply before sending the next where order matters.
- A subscription sent by POST gets one answer at once: a failure. An endpoint built without `.socket(..)` has no WebSocket route and answers the upgrade with 405, which `connect` reports as `Error::Status(405)`.

Every WebSocket message is binary: `kind:u8  id:u32 (big-endian)  payload`.

| From | Kind | Payload | Meaning |
|---|---|---|---|
| client | 0 start | a wireql request | run it under this id |
| client | 1 stop | none | end the operation with this id |
| server | 0 next | a wireql response | one answer: a reply, or one event |
| server | 1 complete | none | no more answers for this id; it can be used again |

- The client picks the ids. A query or mutation gets one `next` and a `complete`; a subscription a `next` per event, and a `complete` if its events end.
- After `stop` the server says nothing more about the id, not even `complete`.
- A failed or invalid request is a `next` with a failure response, like over POST. A message the server cannot read, a `start` with an id that is running, or more than 1024 operations at once closes the socket with code 1008 and a reason.
- There is no message saying "subscribed". The server does start an operation before it reads the next message from the same socket, so a subscription whose resolver registers its listener without waiting sees the events caused by later messages on that socket. Across connections there is no such order.
- No keep-alive beyond WebSocket pings.

No TLS, authentication or compression: put the router behind whatever
provides those. The client is built without TLS support, so it speaks plain
`http://` and `ws://` only.

## Wire format (version 1)

Integers are LEB128 varints; signed integers are zigzag-encoded first.
Floats are little-endian fixed width. Strings and bytes are length-prefixed.

### Request

```
Request   := version:u8 (=1)  op:u8 (0 query, 1 mutation, 2 subscription)  Selection
Selection := count  Field*
Field     := fieldId  [Args]  [Selection | UnionSel]
Args      := count  (argId  Value)*          only if the field declares arguments
UnionSel  := count  (variantId  Selection)*  only if the field is a union
InputVal  := count  (fieldId  Value)*        the Value of an input-typed argument
```

Whether `Args`, `Selection` or `UnionSel` follows a field id is known from the
schema, so there are no flag bytes. A nullable argument value starts with a
presence byte. The fields of an input value come in ascending id order; a
field that is left out takes its default on the server, which is how an older
client keeps working after a field is added.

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

### Subscriptions

A subscription request (op 2) has exactly one field in its root selection.
Each event is a Response to that request, in the format above. How the
responses are delimited is the transport's business: see the WebSocket
messages under HTTP transport.

### Text form

Requests have a text form, for logs, tests and tools. `to_text` prints it
and `Request::parse(schema, text)` reads it back into the same request:

```
query { user(id: 1) { name posts(first: 2) { title } } }
query { search(text: "rust") { on User { name } on Post { title tags } } }
mutation { createPost(post: {authorId: 1, title: "Hi", tags: ["a"]}) { id } }
subscription { postCreated(authorId: null) { title } }
```

- Fields, arguments, input fields, union variants and enum values go by name. Bytes are `0x` and hex digits.
- Commas are optional, whitespace is free, `//` starts a comment.
- A value is read by the type the schema gives it, so `1` can be an `i32`, a `u64` or an `f64`.
- Errors carry a line and column. A parsed request has passed every check a binary one does.

`Response::to_text(schema, request)` prints a response with field names, and
error paths as `user.posts[0].title`:

```
{ user: { name: "Ada", email: null, posts: [{ title: "Why Rust" }] } }
error at user.email: email is private
```

The text form is a convenience on top of the binary one: nothing sends it
over the network, and there is no text endpoint.

### Limits enforced when decoding

- Selections nest at most 64 levels deep.
- A count can never exceed the bytes that remain, so hostile input cannot force large allocations.
- A request that decodes is valid for the schema: unknown ids, duplicate or missing arguments, wrong value types and empty selections are rejected.

## Not done yet

- A "subscribed" acknowledgement on the socket.
- Authorization helpers. A resolver can refuse by returning `Err`, but the HTTP handler receives only the request bytes, so a per-request identity (from a header) does not reach the resolvers yet.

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

Client and server as two processes, over HTTP. Start the server, then run
the client in another terminal:

```bash
cargo run -p wireql-example --bin server
```

```bash
cargo run -p wireql-example --bin client
```
