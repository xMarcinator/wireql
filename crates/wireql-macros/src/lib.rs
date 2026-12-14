//! Procedural macros for wireql. Use them through the `wireql` crate.

mod object;
mod resolvers;
mod schema;
mod select;

use proc_macro::TokenStream;
use proc_macro2::{Group, Span, TokenStream as TokenStream2, TokenTree};
use syn::{parse_macro_input, DeriveInput, Error, ItemImpl, ItemMod};

/// Give every token of `tokens` the span `span`, so that an error about the
/// whole expression is reported there and not at the macro invocation.
fn respan(tokens: TokenStream2, span: Span) -> TokenStream2 {
    tokens
        .into_iter()
        .map(|tree| match tree {
            TokenTree::Group(g) => {
                let mut group = Group::new(g.delimiter(), respan(g.stream(), span));
                group.set_span(span);
                TokenTree::Group(group)
            }
            mut other => {
                other.set_span(span);
                other
            }
        })
        .collect()
}

/// Request and decode a wireql selection as a named struct.
///
/// ```ignore
/// #[derive(wireql::Select)]
/// #[wireql(on = schema::User)]
/// struct UserCard {
///     name: String,                       // schema field `name`
///     email: Option<String>,              // `string?`
///     #[wireql(field = posts, args(first = 2))]
///     recent: Vec<PostTitle>,             // nested struct that also derives Select
///     #[wireql(with = schema::user::posts(schema::post::title()))]
///     titles: Vec<String>,                // any selector expression
/// }
/// ```
///
/// Every field is checked against the schema at compile time: an unknown
/// field name or a Rust type that does not match the schema type is an error.
#[proc_macro_derive(Select, attributes(wireql))]
pub fn derive_select(input: TokenStream) -> TokenStream {
    let input = parse_macro_input!(input as DeriveInput);
    select::expand(input).unwrap_or_else(Error::into_compile_error).into()
}

/// Define a wireql schema in Rust. The module's structs and enums *are* the
/// schema; no `.wql` file or build script is involved.
///
/// ```ignore
/// #[wireql::schema]
/// pub mod api {
///     pub enum Role {
///         #[id(1)] Admin,
///         #[id(2)] Member,
///     }
///
///     pub struct User {
///         #[id(1)] id: u64,
///         #[id(2)] email: Option<String>,               // nullable
///         #[id(3)] role: Role,
///         // A field with arguments is written as a function type.
///         #[id(4)] posts: fn(#[id(1)] #[default(10)] first: u32) -> Vec<Post>,
///     }
///
///     pub struct Post {
///         #[id(1)] title: String,
///     }
///
///     // An enum whose variants hold structs is a union.
///     pub enum SearchResult {
///         #[id(1)] User(User),
///         #[id(2)] Post(Post),
///     }
///
///     // `#[input]` makes a struct usable as an argument.
///     #[input]
///     pub struct NewPost {
///         #[id(1)] title: String,
///         #[id(2)] #[default("")] body: String,
///     }
///
///     // `Query`, `Mutation` and `Subscription` are the roots.
///     pub struct Query {
///         #[id(1)] user: fn(#[id(1)] id: u64) -> Option<User>,
///     }
/// }
/// ```
///
/// The module is replaced by the same code `wireql-codegen` generates from a
/// `.wql` file: typed selectors (`api::user::email()`), structs with the plain
/// fields (`api::User`), `api::query(..)`, and `api::server::Resolvers`.
/// `api::SCHEMA_SOURCE` holds the schema in `.wql` form, for export.
///
/// Types: `bool`, `i32`, `i64`, `u32`, `u64`, `f32`, `f64`, `String`,
/// `Vec<u8>` (bytes), `Option<T>` (nullable), `Vec<T>` (list), and the names
/// of other items in the module.
///
/// Every field, argument and variant needs `#[id(n)]`. Ids are what goes on
/// the wire: never change or reuse one.
#[proc_macro_attribute]
pub fn schema(args: TokenStream, input: TokenStream) -> TokenStream {
    let module = parse_macro_input!(input as ItemMod);
    schema::expand(args.into(), module).unwrap_or_else(Error::into_compile_error).into()
}

/// Let the members of a struct resolve the schema fields of the same name.
///
/// ```ignore
/// #[derive(Clone, wireql::Object)]
/// #[wireql(on = schema::User)]
/// struct UserRow {
///     id: u64,                    // resolves `User.id`
///     name: String,               // resolves `User.name`
///     #[wireql(field = email)]
///     mail: Option<String>,       // resolves `User.email`
///     #[wireql(skip)]
///     password_hash: String,      // not a schema field
/// }
/// ```
///
/// Checked at compile time: every member must name a schema field (or be
/// skipped) and have the Rust type of the field's schema type. Fields the
/// struct has no member for need a method in a [`macro@resolvers`] block.
#[proc_macro_derive(Object, attributes(wireql))]
pub fn derive_object(input: TokenStream) -> TokenStream {
    let input = parse_macro_input!(input as DeriveInput);
    object::expand(input).unwrap_or_else(Error::into_compile_error).into()
}

/// Turn the `async fn`s of an impl block into resolvers for the schema
/// fields of the same name.
///
/// ```ignore
/// #[wireql::resolvers(on = schema::User, ctx = Backend)]
/// impl UserRow {
///     async fn posts(&self, ctx: &Backend, first: u32) -> Result<Vec<PostRow>, String> {
///         ctx.posts_by_author.load(self.id).await.map(|p| p.unwrap_or_default())
///     }
/// }
///
/// // Root fields are resolved by the context itself.
/// #[wireql::resolvers(on = schema::Query, ctx = Backend)]
/// impl Backend {
///     async fn user(&self, id: u64) -> Result<Option<UserRow>, String> { .. }
/// }
/// ```
///
/// A method takes `&self`, optionally the context (its one reference
/// parameter), and any of the field's schema arguments, by name. It returns
/// `Result<T, String>` where `T` is the field's type, with the types named
/// in your `Types` impl standing in for schema structs.
#[proc_macro_attribute]
pub fn resolvers(args: TokenStream, input: TokenStream) -> TokenStream {
    let block = parse_macro_input!(input as ItemImpl);
    resolvers::expand(args.into(), block).unwrap_or_else(Error::into_compile_error).into()
}
