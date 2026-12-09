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
//! ```

mod parser;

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

/// Names of the two root structs created by `query { }` and `mutation { }`.
pub const QUERY_ROOT: &str = "Query";
pub const MUTATION_ROOT: &str = "Mutation";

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

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Schema {
    pub structs: Vec<Struct>,
    pub enums: Vec<Enum>,
    pub unions: Vec<Union>,
    /// Index of the `query { }` root struct, if declared.
    pub query: Option<usize>,
    /// Index of the `mutation { }` root struct, if declared.
    pub mutation: Option<usize>,
}

impl Schema {
    /// Parse and validate schema source text.
    pub fn parse(src: &str) -> Result<Schema> {
        parser::parse(src)
    }

    pub fn is_root(&self, struct_index: usize) -> bool {
        self.query == Some(struct_index) || self.mutation == Some(struct_index)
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
}
