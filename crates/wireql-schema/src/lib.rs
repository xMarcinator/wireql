//! Schema model and parser for the wireql schema language.
//!
//! ```text
//! enum Role { 1: admin  2: member }
//!
//! struct User {
//!   1: id    u64
//!   2: email string?                       // `?` = nullable
//!   3: posts(1: first u32 = 10) [Post]     // arguments, defaults, lists
//! }
//!
//! union SearchResult { 1: User  2: Post }
//!
//! query    { 1: user(1: id u64) User? }
//! mutation { 1: createPost(1: title string) Post }
//! subscription { 1: postCreated Post }      // a stream of values
//! ```

mod parser;

/// Positions, tokens and an outline of a schema file, for editor tooling.
/// [`Schema::parse`] is all a build needs; this is what a language server
/// uses to place errors and find declarations.
pub mod syntax {
    pub use crate::parser::{
        analyze, lex, line_of, Analysis, Decl, DeclKind, Diagnostic, Outline, Span, Tok, Token, TypeRef,
    };
}

use std::fmt;

/// The single error type used across all wireql crates.
#[derive(Debug, Clone, PartialEq)]
pub struct Error(pub String);

impl Error {
    pub fn new(msg: impl Into<String>) -> Self {
        Error(msg.into())
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Error {}

pub type Result<T> = std::result::Result<T, Error>;

/// Return early with a formatted [`Error`].
#[macro_export]
macro_rules! bail {
    ($($t:tt)*) => { return ::std::result::Result::Err($crate::Error(format!($($t)*))) };
}

/// Names of the root structs created by `query { }`, `mutation { }` and
/// `subscription { }`.
pub const QUERY_ROOT: &str = "Query";
pub const MUTATION_ROOT: &str = "Mutation";
pub const SUBSCRIPTION_ROOT: &str = "Subscription";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scalar {
    Bool,
    I32,
    I64,
    U32,
    U64,
    F32,
    F64,
    String,
    Bytes,
}

impl Scalar {
    pub fn from_name(name: &str) -> Option<Scalar> {
        Some(match name {
            "bool" => Scalar::Bool,
            "i32" => Scalar::I32,
            "i64" => Scalar::I64,
            "u32" => Scalar::U32,
            "u64" => Scalar::U64,
            "f32" => Scalar::F32,
            "f64" => Scalar::F64,
            "string" => Scalar::String,
            "bytes" => Scalar::Bytes,
            _ => return None,
        })
    }
}

/// The shape of a type. Indices point into the vectors on [`Schema`].
#[derive(Debug, Clone, PartialEq)]
pub enum Kind {
    Scalar(Scalar),
    Enum(usize),
    Struct(usize),
    Union(usize),
    /// An input: a struct-shaped argument value.
    Input(usize),
    List(Box<Type>),
}

#[derive(Debug, Clone, PartialEq)]
pub struct Type {
    pub kind: Kind,
    pub nullable: bool,
}

impl Type {
    /// The innermost kind once all list wrappers are removed.
    pub fn base(&self) -> &Kind {
        match &self.kind {
            Kind::List(item) => item.base(),
            kind => kind,
        }
    }

    /// True when the type contains no struct or union, so it needs no selection.
    pub fn is_leaf(&self) -> bool {
        matches!(self.base(), Kind::Scalar(_) | Kind::Enum(_))
    }

    /// True when the type can be sent by a client: scalars, enums, inputs
    /// and lists of those.
    pub fn is_input(&self) -> bool {
        matches!(self.base(), Kind::Scalar(_) | Kind::Enum(_) | Kind::Input(_))
    }
}

/// A default value for an argument, as written in the schema.
#[derive(Debug, Clone, PartialEq)]
pub enum Literal {
    Null,
    Bool(bool),
    Int(i64),
    UInt(u64),
    Float(f64),
    Str(String),
    /// The numeric id of an enum value.
    Enum(u32),
}

#[derive(Debug, Clone, PartialEq)]
pub struct Arg {
    pub id: u32,
    pub name: String,
    pub ty: Type,
    pub default: Option<Literal>,
}

impl Arg {
    /// An argument the client must always send.
    pub fn is_required(&self) -> bool {
        !self.ty.nullable && self.default.is_none()
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Field {
    pub id: u32,
    pub name: String,
    pub args: Vec<Arg>,
    pub ty: Type,
}

impl Field {
    pub fn arg(&self, id: u32) -> Option<&Arg> {
        self.args.iter().find(|a| a.id == id)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Struct {
    pub name: String,
    pub fields: Vec<Field>,
}

impl Struct {
    pub fn field(&self, id: u32) -> Option<&Field> {
        self.fields.iter().find(|f| f.id == id)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Enum {
    pub name: String,
    /// `(id, name)` pairs.
    pub values: Vec<(u32, String)>,
}

impl Enum {
    pub fn value_name(&self, id: u32) -> Option<&str> {
        self.values.iter().find(|(i, _)| *i == id).map(|(_, n)| n.as_str())
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Union {
    pub name: String,
    /// `(variant id, struct index)` pairs.
    pub variants: Vec<(u32, usize)>,
}

impl Union {
    /// The struct index for a variant id.
    pub fn variant(&self, id: u32) -> Option<usize> {
        self.variants.iter().find(|(i, _)| *i == id).map(|(_, s)| *s)
    }
}

/// A struct-shaped argument value. Its fields are declared like arguments.
#[derive(Debug, Clone, PartialEq)]
pub struct Input {
    pub name: String,
    pub fields: Vec<Arg>,
}

impl Input {
    pub fn field(&self, id: u32) -> Option<&Arg> {
        self.fields.iter().find(|f| f.id == id)
    }
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Schema {
    pub structs: Vec<Struct>,
    pub enums: Vec<Enum>,
    pub unions: Vec<Union>,
    pub inputs: Vec<Input>,
    /// Index of the `query { }` root struct, if declared.
    pub query: Option<usize>,
    /// Index of the `mutation { }` root struct, if declared.
    pub mutation: Option<usize>,
    /// Index of the `subscription { }` root struct, if declared. Each of its
    /// fields is a stream of values of the field's type.
    pub subscription: Option<usize>,
}

impl Schema {
    /// Parse and validate schema source text.
    pub fn parse(src: &str) -> Result<Schema> {
        parser::parse(src)
    }

    pub fn is_root(&self, struct_index: usize) -> bool {
        let root = Some(struct_index);
        self.query == root || self.mutation == root || self.subscription == root
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_a_schema() {
        let s = Schema::parse(
            r#"
            enum Role { 1: admin, 2: member }
            struct User {
              1: id u64
              2: email string?
              3: role Role
              4: posts(1: first u32 = 10, 2: tag string?) [Post]
            }
            struct Post { 1: title string  2: author User }
            union Hit { 1: User  2: Post }
            query { 1: user(1: id u64) User?  2: search(1: text string, 2: role Role = member) [Hit] }
            "#,
        )
        .unwrap();
        assert_eq!(s.structs.len(), 3);
        let user = &s.structs[0];
        assert!(user.fields[1].ty.nullable);
        assert_eq!(user.fields[3].args[0].default, Some(Literal::UInt(10)));
        assert!(!user.fields[3].args[1].is_required());
        let q = &s.structs[s.query.unwrap()];
        assert_eq!(q.fields[1].args[1].default, Some(Literal::Enum(2)));
        assert!(s.mutation.is_none());
    }

    #[test]
    fn rejects_bad_schemas() {
        let bad = [
            "struct A { 1: x u32  1: y u32 }",        // duplicate id
            "struct A { 1: x u32  2: x u32 }",        // duplicate name
            "struct A { 1: x Missing }",              // unknown type
            "struct A { 0: x u32 }",                  // id must be >= 1
            "struct A { 1: x(1: a A) u32 }",          // struct as argument
            "struct A { 1: x(1: a u32 = \"s\") u32 }", // default of wrong type
            "struct A { 1: x u32 } union U { 1: u32 }", // union of non-struct
            "struct Query { 1: x u32 }",              // reserved name
            "struct A { 1: x u32 } struct A { 1: y u32 }",
        ];
        for src in bad {
            assert!(Schema::parse(src).is_err(), "should reject: {src}");
        }
    }

    #[test]
    fn parses_inputs() {
        let schema = Schema::parse(
            "enum Kind { 1: a 2: b }
             input Tag { 1: name string }
             input NewPost { 1: title string, 2: body string = \"\", 3: tags [Tag], 4: kind Kind = b, 5: note string? }
             mutation { 1: create(1: post NewPost, 2: more [NewPost]?) u32 }",
        )
        .unwrap();
        assert_eq!(schema.inputs.len(), 2);
        let post = &schema.inputs[1];
        assert_eq!(post.name, "NewPost");
        assert!(post.fields[0].is_required() && !post.fields[1].is_required() && !post.fields[4].is_required());
        assert_eq!(post.fields[2].ty.base(), &Kind::Input(0));
        assert_eq!(post.fields[3].default, Some(Literal::Enum(2)));
        let create = &schema.structs[0].fields[0];
        assert_eq!(create.args[0].ty.kind, Kind::Input(1));
        assert!(create.args[0].ty.is_input() && !create.args[0].ty.is_leaf());
    }

    #[test]
    fn rejects_bad_inputs() {
        let bad = [
            ("input I { 1: x u32 } struct A { 1: i I }", "can only be used as an argument type"),
            ("input I { 1: x u32 } struct A { 1: i [I]? }", "can only be used as an argument type"),
            ("struct A { 1: x u32 } input I { 1: a A }", "must be a scalar, an enum, an input"),
            ("struct A { 1: x u32 } union U { 1: A } input I { 1: u [U] }", "must be a scalar, an enum, an input"),
            ("input I { 1: next I? }", "contains itself"),
            ("input A { 1: b [B] } input B { 1: a A? }", "contains itself"),
            ("input I { 1: x u32, 1: y u32 }", "id 1 is used twice"),
            ("input I { 1: x u32, 2: x u32 }", "declared twice"),
            ("input I { 1: x u32 } input I { 1: y u32 }", "declared twice"),
            ("input J { 1: x u32 } input I { 1: j J = 3 }", "defaults are not supported for input-typed"),
            ("input I { }", "needs at least one field"),
            ("input I { 1: x(1: a u32) u32 }", "expected a name"),
            ("input I { 1: x u32 } union U { 1: I }", "must be a struct"),
        ];
        for (src, want) in bad {
            let err = Schema::parse(src).expect_err(src).to_string();
            assert!(err.contains(want), "{src}: got `{err}`, want `{want}`");
        }
    }

    /// The text an error or a name points at.
    fn at(src: &str, span: syntax::Span) -> &str {
        &src[span.start..span.end]
    }

    #[test]
    fn errors_point_at_their_cause() {
        let cases = [
            ("struct A { 1: x u32 € }", "€", "unexpected character"),                 // lexer
            ("struct A { 1: x \"abc\n }", "\"abc", "unterminated string"),            // lexer
            ("struct A { 1: x u32 ", "", "expected a numeric id, found end of file"), // parser, at the end
            ("struct A { x: u32 }", "x", "expected a numeric id"),                    // parser
            ("struct A {\n  1: x u32\n  2: y Missing\n}", "Missing", "unknown type"), // resolver
            ("struct A { 1: x [Missing]? }", "Missing", "unknown type"),
            ("struct A { 1: x u32, 2: y u32, 1: z u32 }", "z", "id 1 is used twice"),
            ("struct A { 1: x(1: n u32 = \"s\") u32 }", "\"s\"", "does not fit"),
            ("struct A { 1: x u32 } struct A { 1: y u32 }", "A", "declared twice"),
            ("input I { 1: next I? }", "I", "contains itself"),
            ("struct A { 1: x u32 } union U { 1: A, 2: u32 }", "u32", "must be a struct"),
        ];
        for (src, text, message) in cases {
            let analysis = syntax::analyze(src);
            let error = analysis.error.unwrap_or_else(|| panic!("should be rejected: {src}"));
            assert!(error.message.contains(message), "{src}: got `{}`", error.message);
            assert_eq!(at(src, error.span), text, "{src}: {}", error.message);
            assert!(analysis.schema.is_none());
        }
        // The duplicate, not the first declaration.
        let src = "struct A { 1: x u32 } struct A { 1: y u32 }";
        assert_eq!(syntax::analyze(src).error.unwrap().span.start, src.rfind('A').unwrap());
    }

    #[test]
    fn spans_are_byte_offsets_after_multi_byte_text() {
        // A comment and a string with non-ASCII text before the error.
        let src = "// größe ✓ 日本\nstruct A { 1: x(1: s string = \"é✓\") Nope }";
        let error = syntax::analyze(src).error.unwrap();
        assert_eq!(at(src, error.span), "Nope");
        assert_eq!(Schema::parse(src).unwrap_err().to_string(), "line 2: unknown type `Nope`");
    }

    #[test]
    fn outline_lists_declarations_and_references() {
        let src = "enum Role { 1: admin }
struct User { 1: role Role, 2: posts(1: f Filter?) [Post] }
struct Post { 1: author User }
union Hit { 1: User, 2: Post }
input Filter { 1: role Role }
query { 1: hits [Hit] }";
        let analysis = syntax::analyze(src);
        assert!(analysis.error.is_none());
        let decls: Vec<_> = analysis.outline.decls.iter().map(|d| (d.kind, d.name.as_str(), at(src, d.name_span))).collect();
        assert_eq!(
            decls,
            [
                (syntax::DeclKind::Enum, "Role", "Role"),
                (syntax::DeclKind::Struct, "User", "User"),
                (syntax::DeclKind::Struct, "Post", "Post"),
                (syntax::DeclKind::Union, "Hit", "Hit"),
                (syntax::DeclKind::Input, "Filter", "Filter"),
                (syntax::DeclKind::Query, "Query", "query"),
            ]
        );
        assert_eq!(at(src, analysis.outline.decls[2].span), "struct Post { 1: author User }");
        let refs: Vec<_> = analysis.outline.refs.iter().map(|r| r.name.as_str()).collect();
        assert_eq!(refs, ["Role", "Filter", "Post", "User", "User", "Post", "Role", "Hit"]);
        assert!(analysis.outline.refs.iter().all(|r| at(src, r.span) == r.name));

        // Items before an error stay in the outline.
        let broken = syntax::analyze("struct A { 1: x u32 }\nstruct B { 1: y }");
        assert!(broken.error.is_some());
        assert_eq!(broken.outline.decls.len(), 1);
    }

    #[test]
    fn parses_subscriptions() {
        let s = Schema::parse("struct Post { 1: id u64 }\nsubscription { 1: postCreated(1: author u64?) Post  2: ticks u32 }").unwrap();
        let root = s.subscription.unwrap();
        assert!(s.is_root(root) && s.query.is_none());
        assert_eq!(s.structs[root].name, SUBSCRIPTION_ROOT);
        assert_eq!(s.structs[root].fields.len(), 2);

        for (src, want) in [
            ("struct Subscription { 1: x u32 }", "reserved; use a `subscription { }` block"),
            ("subscription { 1: x u32 } struct A { 1: s Subscription }", "cannot be used as a field type"),
            ("subscription { 1: x u32 } subscription { 1: y u32 }", "declared twice"),
        ] {
            let err = Schema::parse(src).unwrap_err().to_string();
            assert!(err.contains(want), "{src}: {err}");
        }
    }
}
