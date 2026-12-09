//! Procedural macros for wireql. Use them through the `wireql` crate.

mod schema;
mod select;

use proc_macro::TokenStream;
use syn::{parse_macro_input, DeriveInput, Error, ItemMod};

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
///     // `Query` and `Mutation` are the roots.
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
