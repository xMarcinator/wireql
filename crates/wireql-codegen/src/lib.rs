//! Generates typed Rust code from a wireql schema.
//!
//! Use it from a build script:
//!
//! ```ignore
//! fn main() {
//!     wireql_codegen::compile("schema.wql").unwrap();
//! }
//! ```
//!
//! The generated code refers to the `wireql` crate, which must be a
//! dependency of the crate that includes it.
//!
//! What is generated, for a schema with `struct User`, `enum Role` and
//! `union SearchResult`:
//!
//! * `schema()` – the parsed schema, embedded in the binary.
//! * `enum Role` – a Rust enum with an `Unknown(u32)` variant for forward compatibility.
//! * Client: `mod user` with one selector function per field (`user::name()`),
//!   `mod search_result` with `on(..)`, and `query(..)` / `mutation(..)` / `subscription(..)`.
//! * Server: `mod server` with a `Resolvers` trait (one method per field)
//!   and `server::execute`.

use std::fmt::Write as _;
use std::path::Path;

use wireql_schema::{Error, Field, Input, Kind, Literal, Result, Scalar, Schema, Struct, Type, MUTATION_ROOT, QUERY_ROOT, SUBSCRIPTION_ROOT};

/// Code generation options.
#[derive(Debug, Clone)]
pub struct Config {
    client: bool,
    server: bool,
}

impl Default for Config {
    fn default() -> Self {
        Config { client: true, server: true }
    }
}

impl Config {
    pub fn new() -> Self {
        Self::default()
    }

    /// Generate typed selectors (needs the `client` feature of `wireql`).
    pub fn client(mut self, on: bool) -> Self {
        self.client = on;
        self
    }

    /// Generate the `Resolvers` trait (needs the `server` feature of `wireql`).
    pub fn server(mut self, on: bool) -> Self {
        self.server = on;
        self
    }

    /// Generate Rust source from schema text.
    pub fn generate(&self, src: &str) -> Result<String> {
        let schema = Schema::parse(src)?;
        let mut o = String::new();
        gen_common(&mut o, &schema, src);
        if self.client {
            gen_client(&mut o, &schema);
        }
        if self.server {
            gen_server(&mut o, &schema, self.client);
        }
        Ok(o)
    }

    /// For build scripts: read `path`, generate code and write it to
    /// `$OUT_DIR/<file stem>.wireql.rs`, where `wireql::include_schema!` finds it.
    pub fn compile(&self, path: impl AsRef<Path>) -> Result<()> {
        let path = path.as_ref();
        let io = |what: &str, e: std::io::Error| Error(format!("{what} {}: {e}", path.display()));
        println!("cargo:rerun-if-changed={}", path.display());
        let src = std::fs::read_to_string(path).map_err(|e| io("cannot read", e))?;
        let code = self.generate(&src).map_err(|e| Error(format!("{}: {e}", path.display())))?;
        let out_dir = std::env::var_os("OUT_DIR").ok_or_else(|| Error::new("OUT_DIR is not set; call this from build.rs"))?;
        let stem = path.file_stem().and_then(|s| s.to_str()).ok_or_else(|| Error::new("schema path has no file name"))?;
        let out = Path::new(&out_dir).join(format!("{stem}.wireql.rs"));
        std::fs::write(&out, code).map_err(|e| io("cannot write output for", e))
    }
}

/// Generate client and server code from schema text.
pub fn generate(src: &str) -> Result<String> {
    Config::new().generate(src)
}

/// Generate client and server code from a schema file. See [`Config::compile`].
pub fn compile(path: impl AsRef<Path>) -> Result<()> {
    Config::new().compile(path)
}

// ---------------------------------------------------------------- names

/// The number that stands for a field name in `wireql::NamedField`.
/// FNV-1a over the snake_case name.
#[doc(hidden)]
pub fn field_hash(name: &str) -> u64 {
    snake(name).bytes().fold(0xcbf2_9ce4_8422_2325, |h, b| (h ^ b as u64).wrapping_mul(0x0000_0100_0000_01b3))
}

/// `createPost` / `SearchResult` -> `create_post` / `search_result`.
#[doc(hidden)]
pub fn snake(name: &str) -> String {
    let mut out = String::new();
    let mut prev_lower = false;
    for c in name.chars() {
        if c.is_ascii_uppercase() && prev_lower {
            out.push('_');
        }
        prev_lower = c.is_ascii_lowercase() || c.is_ascii_digit();
        out.push(c.to_ascii_lowercase());
    }
    out
}

/// `createPost` / `created_at` -> `CreatePost` / `CreatedAt`.
fn pascal(name: &str) -> String {
    name.split('_')
        .filter(|p| !p.is_empty())
        .map(|p| {
            let mut cs = p.chars();
            let first = cs.next().unwrap().to_ascii_uppercase();
            format!("{first}{}", cs.as_str())
        })
        .collect()
}

/// Make a name usable as a Rust identifier.
fn ident(name: &str) -> String {
    const KEYWORDS: &[&str] = &[
        "as", "break", "const", "continue", "dyn", "else", "enum", "extern", "false", "fn", "for", "if", "impl",
        "in", "let", "loop", "match", "mod", "move", "mut", "pub", "ref", "return", "static", "struct", "trait",
        "true", "type", "unsafe", "use", "where", "while", "async", "await", "abstract", "become", "box", "do",
        "final", "macro", "override", "priv", "try", "typeof", "unsized", "virtual", "yield", "gen",
    ];
    match name {
        "self" | "Self" | "super" | "crate" | "_" => format!("{name}_"),
        n if KEYWORDS.contains(&n) => format!("r#{n}"),
        n => n.to_string(),
    }
}

fn module(name: &str) -> String {
    ident(&snake(name))
}

// ---------------------------------------------------------------- types

fn scalar(s: Scalar) -> &'static str {
    match s {
        Scalar::Bool => "bool",
        Scalar::I32 => "i32",
        Scalar::I64 => "i64",
        Scalar::U32 => "u32",
        Scalar::U64 => "u64",
        Scalar::F32 => "f32",
        Scalar::F64 => "f64",
        Scalar::String => "::std::string::String",
        Scalar::Bytes => "::std::vec::Vec<u8>",
    }
}

/// The Rust type for a schema type, as seen from a module one level below
/// the generated root. `composite` renders struct and union kinds.
fn rust_type(s: &Schema, ty: &Type, composite: &dyn Fn(&Kind) -> String) -> String {
    let inner = match &ty.kind {
        Kind::Scalar(sc) => scalar(*sc).to_string(),
        Kind::Enum(e) => format!("super::{}", s.enums[*e].name),
        Kind::Input(i) => format!("super::{}", s.inputs[*i].name),
        Kind::List(item) => format!("::std::vec::Vec<{}>", rust_type(s, item, composite)),
        kind => composite(kind),
    };
    if ty.nullable {
        format!("::std::option::Option<{inner}>")
    } else {
        inner
    }
}

fn leaf_type(s: &Schema, ty: &Type) -> String {
    rust_type(s, ty, &|_| unreachable!("leaf types contain no struct or union"))
}

/// The type as written in the schema language, for doc comments.
fn schema_type(s: &Schema, ty: &Type) -> String {
    let inner = match &ty.kind {
        Kind::Scalar(sc) => format!("{sc:?}").to_lowercase(),
        Kind::Enum(e) => s.enums[*e].name.clone(),
        Kind::Struct(i) => s.structs[*i].name.clone(),
        Kind::Union(u) => s.unions[*u].name.clone(),
        Kind::Input(i) => s.inputs[*i].name.clone(),
        Kind::List(item) => format!("[{}]", schema_type(s, item)),
    };
    if ty.nullable {
        format!("{inner}?")
    } else {
        inner
    }
}

fn is_plain_string(ty: &Type) -> bool {
    !ty.nullable && ty.kind == Kind::Scalar(Scalar::String)
}

// ---------------------------------------------------------------- common

const ALLOW: &str = "#[allow(dead_code, unused_variables, unused_mut, non_camel_case_types, non_snake_case, clippy::all)]";

fn gen_common(o: &mut String, s: &Schema, src: &str) {
    let _ = writeln!(o, "// @generated by wireql-codegen. Do not edit.\n");
    let _ = writeln!(o, "/// The schema source this code was generated from.");
    let _ = writeln!(o, "pub const SCHEMA_SOURCE: &str = {src:?};\n");
    let _ = writeln!(
        o,
        "/// The parsed schema.
pub fn schema() -> &'static wireql::Schema {{
    static SCHEMA: ::std::sync::OnceLock<wireql::Schema> = ::std::sync::OnceLock::new();
    SCHEMA.get_or_init(|| wireql::Schema::parse(SCHEMA_SOURCE).expect(\"generated schema is valid\"))
}}\n"
    );

    for e in &s.enums {
        let name = &e.name;
        let _ = writeln!(o, "#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]\npub enum {name} {{");
        for (_, v) in &e.values {
            let _ = writeln!(o, "    {},", pascal(v));
        }
        let _ = writeln!(o, "    /// A value added to the schema after this code was generated.\n    Unknown(u32),\n}}\n");

        let _ = writeln!(o, "impl wireql::ToValue for {name} {{\n    fn to_value(&self) -> wireql::Value {{\n        wireql::Value::Enum(match self {{");
        for (id, v) in &e.values {
            let _ = writeln!(o, "            {name}::{} => {id},", pascal(v));
        }
        let _ = writeln!(o, "            {name}::Unknown(id) => *id,\n        }})\n    }}\n}}\n");

        let _ = writeln!(
            o,
            "impl wireql::FromValue for {name} {{\n    fn from_value(v: wireql::Value) -> ::std::result::Result<Self, wireql::Error> {{\n        match v {{"
        );
        for (id, v) in &e.values {
            let _ = writeln!(o, "            wireql::Value::Enum({id}) => ::std::result::Result::Ok({name}::{}),", pascal(v));
        }
        let _ = writeln!(
            o,
            "            wireql::Value::Enum(id) => ::std::result::Result::Ok({name}::Unknown(id)),
            other => ::std::result::Result::Err(wireql::Error(format!(\"expected enum {name}, found {{other:?}}\"))),
        }}
    }}
}}\n"
        );
    }

    for def in &s.inputs {
        gen_input(o, s, def);
    }
}

/// A schema default as a Rust expression of the field's type, at the root.
fn literal_expr(s: &Schema, lit: &Literal, ty: &Type) -> String {
    let inner = match (lit, &ty.kind) {
        (Literal::Null, _) => return "::std::option::Option::None".to_string(),
        (Literal::Bool(b), _) => b.to_string(),
        (Literal::Int(n), _) => n.to_string(),
        (Literal::UInt(n), _) => n.to_string(),
        (Literal::Float(f), Kind::Scalar(Scalar::F32)) => format!("{f:?}f32"),
        (Literal::Float(f), _) => format!("{f:?}f64"),
        (Literal::Str(text), _) => format!("::std::string::String::from({text:?})"),
        (Literal::Enum(id), Kind::Enum(e)) => {
            let def = &s.enums[*e];
            format!("{}::{}", def.name, pascal(def.value_name(*id).expect("validated by the parser")))
        }
        (Literal::Enum(_), _) => unreachable!("enum defaults only fit enum types"),
    };
    if ty.nullable {
        format!("::std::option::Option::Some({inner})")
    } else {
        inner
    }
}

/// An input: one struct shared by client and server.
fn gen_input(o: &mut String, s: &Schema, def: &Input) {
    const STRING: &str = "::std::string::String";
    let name = &def.name;
    let mut fields: Vec<&wireql_schema::Arg> = def.fields.iter().collect();
    fields.sort_by_key(|f| f.id);
    // `leaf_type` renders paths for use inside a module; this is the root.
    let ty = |t: &Type| leaf_type(s, t).replace("super::", "");
    let setter = |t: &Type| {
        if is_plain_string(t) {
            (format!("impl ::std::convert::Into<{STRING}>"), "::std::convert::Into::into(value)")
        } else if t.nullable {
            // Takes the value itself or an `Option` of it.
            (format!("impl ::std::convert::Into<{}>", ty(t)), "::std::convert::Into::into(value)")
        } else {
            (ty(t), "value")
        }
    };

    let _ = writeln!(o, "/// Schema input `{name}`. Build it with [`{name}::new`], then set optional fields.\n#[derive(Debug, Clone, PartialEq)]\npub struct {name} {{");
    for f in &fields {
        let _ = writeln!(o, "    /// `{}`: `{}`\n    pub {}: {},", f.name, schema_type(s, &f.ty), module(&f.name), ty(&f.ty));
    }
    let _ = writeln!(o, "}}\n\n{ALLOW}\nimpl {name} {{");

    let required: Vec<_> = fields.iter().filter(|f| f.is_required()).collect();
    let params: Vec<String> = required.iter().map(|f| format!("{}: {}", module(&f.name), setter(&f.ty).0)).collect();
    let _ = writeln!(o, "    /// The required fields; the others start at their defaults.\n    pub fn new({}) -> Self {{\n        {name} {{", params.join(", "));
    for f in &fields {
        let field = module(&f.name);
        let init = match (&f.default, f.is_required()) {
            (_, true) if is_plain_string(&f.ty) => format!("::std::convert::Into::into({field})"),
            (_, true) => field.clone(),
            (Some(lit), _) => literal_expr(s, lit, &f.ty),
            (None, _) => "::std::option::Option::None".to_string(),
        };
        let _ = writeln!(o, "            {field}: {init},");
    }
    let _ = writeln!(o, "        }}\n    }}");
    for f in fields.iter().filter(|f| !f.is_required()) {
        let field = module(&f.name);
        let (param, value) = setter(&f.ty);
        let _ = writeln!(
            o,
            "\n    /// Field `{}`: `{}`\n    pub fn {field}(mut self, value: {param}) -> Self {{\n        self.{field} = {value};\n        self\n    }}",
            f.name,
            schema_type(s, &f.ty)
        );
    }
    let _ = writeln!(o, "}}\n");

    let _ = writeln!(o, "impl wireql::ToValue for {name} {{\n    fn to_value(&self) -> wireql::Value {{\n        wireql::Value::Input(::std::vec![");
    for f in &fields {
        let _ = writeln!(o, "            ({}, wireql::ToValue::to_value(&self.{})),", f.id, module(&f.name));
    }
    let _ = writeln!(o, "        ])\n    }}\n}}\n");

    let _ = writeln!(
        o,
        "{ALLOW}\nimpl wireql::FromValue for {name} {{
    fn from_value(v: wireql::Value) -> ::std::result::Result<Self, wireql::Error> {{
        let wireql::Value::Input(pairs) = v else {{
            return ::std::result::Result::Err(wireql::Error(format!(\"expected input {name}, found {{v:?}}\")));
        }};"
    );
    for f in &fields {
        let _ = writeln!(o, "        let mut f{}: ::std::option::Option<{}> = ::std::option::Option::None;", f.id, ty(&f.ty));
    }
    let _ = writeln!(o, "        for (id, v) in pairs {{\n            match id {{");
    for f in &fields {
        let _ = writeln!(o, "                {0} => f{0} = ::std::option::Option::Some(wireql::FromValue::from_value(v)?),", f.id);
    }
    let _ = writeln!(o, "                _ => {{}}\n            }}\n        }}\n        ::std::result::Result::Ok({name} {{");
    for f in &fields {
        let field = module(&f.name);
        let value = match (&f.default, f.is_required()) {
            (_, true) => format!(
                "f{}.ok_or_else(|| wireql::Error(::std::string::String::from(\"input {name} is missing field {}\")))?",
                f.id, f.name
            ),
            (Some(lit), _) => format!("f{}.unwrap_or_else(|| {})", f.id, literal_expr(s, lit, &f.ty)),
            (None, _) => format!("f{}.unwrap_or(::std::option::Option::None)", f.id),
        };
        let _ = writeln!(o, "            {field}: {value},");
    }
    let _ = writeln!(o, "        }})\n    }}\n}}\n");
}

// ---------------------------------------------------------------- client

fn gen_client(o: &mut String, s: &Schema) {
    // Each schema struct becomes a Rust struct holding its plain fields. The
    // type also ties selectors to the right struct. Roots are bare markers.
    for (i, def) in s.structs.iter().enumerate() {
        if s.is_root(i) {
            let _ = writeln!(o, "/// Marker for the `{}` root. Select its fields with [`{}`].\npub enum {} {{}}\n", snake(&def.name), module(&def.name), def.name);
        } else {
            gen_data_struct(o, s, def);
        }
        gen_derive_hooks(o, def);
    }
    for def in &s.unions {
        let _ = writeln!(o, "/// Marker for schema union `{0}`. Select its variants with [`{1}::on`].\npub enum {0} {{}}", def.name, module(&def.name));
    }
    o.push('\n');

    for (root, name, op, marker) in [
        (s.query, "query", "Query", QUERY_ROOT),
        (s.mutation, "mutation", "Mutation", MUTATION_ROOT),
        (s.subscription, "subscription", "Subscription", SUBSCRIPTION_ROOT),
    ] {
        if root.is_none() {
            continue;
        }
        let _ = writeln!(
            o,
            "/// Build a typed {name} from a selection of [`{name}`] fields.
pub fn {name}<S: wireql::FieldSet<{marker}>>(selection: S) -> wireql::Operation<{marker}, S> {{
    wireql::Operation::new(schema(), wireql::Op::{op}, selection)
}}\n"
        );
    }

    for def in &s.structs {
        let _ = writeln!(o, "/// Field selectors for `{}`.\n{ALLOW}\npub mod {} {{", def.name, module(&def.name));
        for f in &def.fields {
            gen_client_field(o, s, def, f);
        }
        let _ = writeln!(o, "}}\n");
    }

    for u in &s.unions {
        let n = u.variants.len();
        let names: Vec<&str> = u.variants.iter().map(|(_, st)| s.structs[*st].name.as_str()).collect();
        let tys: Vec<String> = (0..n).map(|i| format!("T{i}")).collect();
        let bounds: Vec<String> = (0..n).map(|i| format!("T{i}: wireql::FieldSet<super::{}>", names[i])).collect();
        let (tys, bounds) = (tys.join(", "), bounds.join(", "));

        let _ = writeln!(o, "/// Variant selection for union `{}`.\n{ALLOW}\npub mod {} {{", u.name, module(&u.name));
        let _ = writeln!(o, "    /// A decoded `{}` value.\n    #[derive(Debug, Clone, PartialEq)]\n    pub enum Out<{tys}> {{", u.name);
        for (i, name) in names.iter().enumerate() {
            let _ = writeln!(o, "        {name}(T{i}),");
        }
        let _ = writeln!(o, "        /// A variant added to the schema after this code was generated.\n        Unknown,\n    }}\n");

        let _ = writeln!(o, "    pub struct On<{tys}> {{");
        for i in 0..n {
            let _ = writeln!(o, "        s{i}: T{i},");
        }
        let _ = writeln!(o, "    }}\n");

        let params: Vec<String> = (0..n).map(|i| format!("{}: T{i}", module(names[i]))).collect();
        let inits: Vec<String> = (0..n).map(|i| format!("s{i}: {}", module(names[i]))).collect();
        let _ = writeln!(
            o,
            "    /// Select fields per variant. Pass `()` for a variant you only want to recognise.
    pub fn on<{bounds}>({}) -> On<{tys}> {{
        On {{ {} }}
    }}\n",
            params.join(", "),
            inits.join(", ")
        );

        let outs: Vec<String> = (0..n).map(|i| format!("<T{i} as wireql::FieldSet<super::{}>>::Out", names[i])).collect();
        let _ = writeln!(o, "    impl<{bounds}> wireql::UnionSelect<super::{}> for On<{tys}> {{", u.name);
        let _ = writeln!(o, "        type Out = Out<{}>;\n", outs.join(", "));
        let _ = writeln!(o, "        fn sub(&self) -> wireql::Sub {{\n            wireql::Sub::Union(::std::vec![");
        for (i, (vid, _)) in u.variants.iter().enumerate() {
            let _ = writeln!(o, "                ({vid}, wireql::collect::<super::{}, _>(&self.s{i})),", names[i]);
        }
        let _ = writeln!(o, "            ])\n        }}\n");
        let _ = writeln!(
            o,
            "        fn read(&self, v: wireql::Value) -> ::std::result::Result<Self::Out, wireql::Error> {{
            let (id, inner) = wireql::into_union(v)?;
            ::std::result::Result::Ok(match id {{"
        );
        for (i, (vid, _)) in u.variants.iter().enumerate() {
            let _ = writeln!(o, "                {vid} => Out::{0}(wireql::read_object::<super::{0}, _>(&self.s{i}, inner)?),", names[i]);
        }
        let _ = writeln!(o, "                _ => Out::Unknown,\n            }})\n        }}\n    }}\n}}\n");
    }
}

/// A field that can be part of the generated struct: a plain value that
/// needs no arguments.
fn is_plain(f: &Field) -> bool {
    f.ty.is_leaf() && !f.args.iter().any(|a| a.is_required())
}

/// `pub struct User { .. }` with every plain field, plus `Select` for it.
fn gen_data_struct(o: &mut String, s: &Schema, def: &Struct) {
    let name = &def.name;
    let m = module(name);
    let plain: Vec<&Field> = def.fields.iter().filter(|f| is_plain(f)).collect();
    let left_out: Vec<String> = def.fields.iter().filter(|f| !is_plain(f)).map(|f| format!("`{}`", f.name)).collect();

    let _ = writeln!(o, "/// Schema struct `{name}` with all its plain fields.\n///");
    let _ = writeln!(o, "/// Request it whole with `{name}::select()`, or pick single fields with [`{m}`].");
    if !left_out.is_empty() {
        let _ = writeln!(
            o,
            "///\n/// Not included, because they are nested or need arguments: {}.\n/// Select those next to it, or in your own `#[derive(Select)]` struct.",
            left_out.join(", ")
        );
    }
    let _ = writeln!(o, "#[derive(Debug, Clone, PartialEq)]\npub struct {name} {{");
    for f in &plain {
        // `leaf_type` renders paths for use inside a module; this is the root.
        let ty = leaf_type(s, &f.ty).replace("super::", "");
        let _ = writeln!(o, "    /// `{}`\n    pub {}: {ty},", schema_type(s, &f.ty), module(&f.name));
    }
    let _ = writeln!(o, "}}\n");

    if plain.is_empty() {
        return;
    }
    let _ = writeln!(o, "impl wireql::Select<{name}> for {name} {{\n    fn push_fields(out: &mut ::std::vec::Vec<wireql::FieldSel>) {{");
    for f in &plain {
        let _ = writeln!(o, "        wireql::FieldSet::<{name}>::push(&{m}::{}(), out);", module(&f.name));
    }
    let _ = writeln!(
        o,
        "    }}\n\n    fn extract_fields(it: &mut ::std::vec::IntoIter<wireql::Value>) -> ::std::result::Result<Self, wireql::Error> {{\n        ::std::result::Result::Ok({name} {{"
    );
    for f in &plain {
        let field = module(&f.name);
        let _ = writeln!(o, "            {field}: wireql::FieldSet::<{name}>::extract(&{m}::{field}(), it)?,");
    }
    let _ = writeln!(o, "        }})\n    }}\n}}\n");
}

/// Hidden functions `#[derive(Select)]` calls: `User::__posts::<Vec<MyPost>>()`.
/// The derive only knows the schema struct's path and the field's name.
fn gen_derive_hooks(o: &mut String, def: &Struct) {
    let name = &def.name;
    let _ = writeln!(o, "{ALLOW}\nimpl {name} {{");
    for f in &def.fields {
        let unit = if f.ty.is_leaf() { "" } else { "<()>" };
        let marker = format!("{}::{}{unit}", module(name), pascal(&f.name));
        let _ = writeln!(
            o,
            "    #[doc(hidden)]
    pub fn __{}<T>() -> <{marker} as wireql::FieldAs<{name}, T>>::Sel
    where
        {marker}: wireql::FieldAs<{name}, T>,
    {{
        <{marker} as wireql::FieldAs<{name}, T>>::sel()
    }}",
            snake(&f.name)
        );
    }
    let _ = writeln!(o, "}}\n");
}

/// The expression that decodes a composite (struct- or union-based) value `v`.
fn client_read(s: &Schema, ty: &Type) -> String {
    let inner = match &ty.kind {
        Kind::List(item) => format!(
            "wireql::into_list(v)?.into_iter().map(|v| -> ::std::result::Result<_, wireql::Error> {{ ::std::result::Result::Ok({}) }}).collect::<::std::result::Result<::std::vec::Vec<_>, wireql::Error>>()?",
            client_read(s, item)
        ),
        Kind::Struct(i) => format!("wireql::read_object::<super::{}, _>(&self.sel, v)?", s.structs[*i].name),
        Kind::Union(u) => format!("wireql::UnionSelect::<super::{}>::read(&self.sel, v)?", s.unions[*u].name),
        _ => unreachable!("composite types end in a struct or union"),
    };
    if ty.nullable {
        format!("match v {{ wireql::Value::Null => ::std::option::Option::None, v => ::std::option::Option::Some({inner}) }}")
    } else {
        inner
    }
}

fn gen_client_field(o: &mut String, s: &Schema, def: &Struct, f: &Field) {
    let fn_name = module(&f.name);
    let ty_name = pascal(&f.name);
    let on = &def.name;

    // For struct and union fields: the trait the nested selection must implement.
    let bound = match f.ty.base() {
        Kind::Struct(i) => Some(format!("wireql::FieldSet<super::{}>", s.structs[*i].name)),
        Kind::Union(u) => Some(format!("wireql::UnionSelect<super::{}>", s.unions[*u].name)),
        _ => None,
    };
    let (generics, bounded, sel_field, sel_param, sel_init) = match &bound {
        Some(b) => ("<S>", format!("<S: {b}>"), "sel: S, ", "sel: S", "sel, "),
        None => ("", String::new(), "", "", ""),
    };

    let mut doc = format!("`{on}.{}`: `{}`", f.name, schema_type(s, &f.ty));
    let optional: Vec<_> = f.args.iter().filter(|a| !a.is_required()).collect();
    if !optional.is_empty() {
        let names: Vec<String> = optional.iter().map(|a| format!("`.{}(..)`", module(&a.name))).collect();
        let _ = write!(doc, "\n    ///\n    /// Optional arguments: {}.", names.join(", "));
    }

    let _ = writeln!(o, "    /// Selector for {doc}\n    pub struct {ty_name}{generics} {{ args: ::std::vec::Vec<(u32, wireql::Value)>, {sel_field}}}\n");

    // Constructor: required arguments, then the nested selection.
    let mut params = Vec::new();
    let mut inits = Vec::new();
    for a in f.args.iter().filter(|a| a.is_required()) {
        let name = module(&a.name);
        if is_plain_string(&a.ty) {
            params.push(format!("{name}: impl ::std::convert::Into<::std::string::String>"));
            inits.push(format!("({}, wireql::ToValue::to_value(&::std::convert::Into::<::std::string::String>::into({name})))", a.id));
        } else {
            params.push(format!("{name}: {}", leaf_type(s, &a.ty)));
            inits.push(format!("({}, wireql::ToValue::to_value(&{name}))", a.id));
        }
    }
    if !sel_param.is_empty() {
        params.push(sel_param.to_string());
    }
    let _ = writeln!(
        o,
        "    /// Select {doc}
    pub fn {fn_name}{bounded}({}) -> {ty_name}{generics} {{
        {ty_name} {{ args: ::std::vec![{}], {sel_init}}}
    }}\n",
        params.join(", "),
        inits.join(", ")
    );

    // Setters for optional arguments.
    if !optional.is_empty() {
        let _ = writeln!(o, "    impl{generics} {ty_name}{generics} {{");
        for a in optional {
            let name = module(&a.name);
            let (ty, value) = if is_plain_string(&a.ty) {
                (
                    "impl ::std::convert::Into<::std::string::String>".to_string(),
                    "&::std::convert::Into::<::std::string::String>::into(value)",
                )
            } else {
                (leaf_type(s, &a.ty), "&value")
            };
            let _ = writeln!(
                o,
                "        /// Argument `{}`: `{}`
        pub fn {name}(mut self, value: {ty}) -> Self {{
            wireql::set_arg(&mut self.args, {}, wireql::ToValue::to_value({value}));
            self
        }}",
                a.name,
                schema_type(s, &a.ty),
                a.id
            );
        }
        let _ = writeln!(o, "    }}\n");
    }

    // FieldSet impl.
    let (out_ty, sub, read) = match (&bound, f.ty.base()) {
        (Some(b), Kind::Struct(i)) => (
            rust_type(s, &f.ty, &|_| format!("<S as {b}>::Out")),
            format!("wireql::Sub::Object(wireql::collect::<super::{}, _>(&self.sel))", s.structs[*i].name),
            client_read(s, &f.ty),
        ),
        (Some(b), Kind::Union(u)) => (
            rust_type(s, &f.ty, &|_| format!("<S as {b}>::Out")),
            format!("wireql::UnionSelect::<super::{}>::sub(&self.sel)", s.unions[*u].name),
            client_read(s, &f.ty),
        ),
        _ => {
            let ty = leaf_type(s, &f.ty);
            let read = format!("<{ty} as wireql::FromValue>::from_value(v)?");
            (ty, "wireql::Sub::None".to_string(), read)
        }
    };
    let _ = writeln!(
        o,
        "    impl{bounded} wireql::FieldSet<super::{on}> for {ty_name}{generics} {{
        type Out = {out_ty};

        fn push(&self, out: &mut ::std::vec::Vec<wireql::FieldSel>) {{
            out.push(wireql::FieldSel {{ id: {}, args: self.args.clone(), sub: {sub} }});
        }}

        fn extract(&self, it: &mut ::std::vec::IntoIter<wireql::Value>) -> ::std::result::Result<Self::Out, wireql::Error> {{
            let v = wireql::next(it)?;
            ::std::result::Result::Ok({read})
        }}
    }}\n",
        f.id
    );

    // `FieldAs`: lets `#[derive(Select)]` build this selector from a Rust
    // type alone. Not possible when arguments are required or for unions.
    if f.args.iter().any(|a| a.is_required()) {
        return;
    }
    match f.ty.base() {
        Kind::Struct(i) => {
            let target = &s.structs[*i].name;
            let _ = writeln!(
                o,
                "    impl<T: wireql::Select<super::{target}>> wireql::FieldAs<super::{on}, {}> for {ty_name}<()> {{
        type Sel = {ty_name}<wireql::Selected<T>>;

        fn sel() -> Self::Sel {{
            {ty_name} {{ args: ::std::vec![], sel: <T as wireql::Select<super::{target}>>::select() }}
        }}
    }}\n",
                rust_type(s, &f.ty, &|_| "T".to_string())
            );
        }
        Kind::Union(_) => {}
        _ => {
            let _ = writeln!(
                o,
                "    impl wireql::FieldAs<super::{on}, {out_ty}> for {ty_name} {{
        type Sel = {ty_name};

        fn sel() -> Self::Sel {{
            {ty_name} {{ args: ::std::vec![] }}
        }}
    }}\n"
            );
        }
    }
}

// ---------------------------------------------------------------- server

/// Rust type of a field on the server. `me` is `Self` inside the trait and
/// `R` inside the adapter.
fn server_type(s: &Schema, ty: &Type, me: &str, of: &str) -> String {
    rust_type(s, ty, &|kind| match kind {
        Kind::Struct(i) => format!("{me}::{}", s.structs[*i].name),
        Kind::Union(u) => format!("{}{of}<{me}>", s.unions[*u].name),
        _ => unreachable!(),
    })
}

/// The expression that turns a resolver's return value `e` into `wireql::Out`.
fn server_out(s: &Schema, ty: &Type, e: &str, union: &str) -> String {
    if ty.is_leaf() {
        return format!("wireql::Out::Value(wireql::ToValue::to_value(&{e}))");
    }
    let inner = |e: &str| match &ty.kind {
        Kind::List(item) => format!("wireql::Out::List({e}.into_iter().map(|x| {}).collect())", server_out(s, item, "x", union)),
        Kind::Struct(_) => format!("wireql::Out::Object(::std::boxed::Box::new({e}))"),
        Kind::Union(u) => format!("{}{union}::into_out({e})", s.unions[*u].name),
        _ => unreachable!(),
    };
    if ty.nullable {
        format!(
            "match {e} {{ ::std::option::Option::Some(x) => {}, ::std::option::Option::None => wireql::Out::Null }}",
            inner("x")
        )
    } else {
        inner(e)
    }
}

/// What a field's resolver returns: the field's type, or for a field of
/// the subscription root a stream of it.
fn field_out(s: &Schema, struct_index: usize, ty: &Type, me: &str, of: &str) -> String {
    let value = server_type(s, ty, me, of);
    if s.subscription == Some(struct_index) {
        format!("wireql::EventStream<{value}>")
    } else {
        value
    }
}

/// The expression that turns a resolver's return value `value` into `wireql::Out`.
fn field_convert(s: &Schema, struct_index: usize, ty: &Type, union: &str) -> String {
    if s.subscription == Some(struct_index) {
        format!("wireql::Out::Stream(wireql::map_events(value, |event| {}))", server_out(s, ty, "event", union))
    } else {
        server_out(s, ty, "value", union)
    }
}

fn method_name(def: &Struct, f: &Field) -> String {
    format!("{}_{}", snake(&def.name), snake(&f.name))
}

fn gen_server(o: &mut String, s: &Schema, client: bool) {
    let _ = writeln!(o, "/// Server side: implement [`server::Resolvers`] and call [`server::execute`].\n{ALLOW}\npub mod server {{");
    const RESULT: &str = "::std::result::Result";
    const STRING: &str = "::std::string::String";

    // The trait: one associated type per struct, one method per field.
    let _ = writeln!(
        o,
        "    /// One method per schema field. Each struct is backed by a type of your
    /// choice; a field's method receives that value as `parent`.
    ///
    /// Implement the methods as `async fn`. Their futures must be `Send`.
    pub trait Resolvers: ::std::marker::Sized + ::std::marker::Send + ::std::marker::Sync {{"
    );
    for (i, def) in s.structs.iter().enumerate() {
        if !s.is_root(i) {
            let _ = writeln!(o, "        /// The value behind schema struct `{0}`.\n        type {0}: ::std::marker::Send + ::std::marker::Sync + 'static;", def.name);
        }
    }
    for (i, def) in s.structs.iter().enumerate() {
        for f in &def.fields {
            let mut params = vec!["&self".to_string()];
            if !s.is_root(i) {
                params.push(format!("parent: &Self::{}", def.name));
            }
            for a in &f.args {
                let name = match module(&a.name) {
                    n if n == "parent" => "parent_".to_string(),
                    n => n,
                };
                params.push(format!("{name}: {}", leaf_type(s, &a.ty)));
            }
            let _ = writeln!(
                o,
                "\n        /// `{}.{}`: `{}`\n        fn {}({}) -> impl ::std::future::Future<Output = {RESULT}<{}, {STRING}>> + ::std::marker::Send;",
                def.name,
                f.name,
                schema_type(s, &f.ty),
                method_name(def, f),
                params.join(", "),
                field_out(s, i, &f.ty, "Self", "")
            );
        }
    }
    let _ = writeln!(o, "    }}\n");

    // Union values.
    for u in &s.unions {
        let _ = writeln!(o, "    /// A value of schema union `{0}`.\n    pub enum {0}<R: Resolvers> {{", u.name);
        for (_, st) in &u.variants {
            let _ = writeln!(o, "        {0}(R::{0}),", s.structs[*st].name);
        }
        let _ = writeln!(o, "    }}\n\n    impl<R: Resolvers> {}<R> {{\n        fn into_out(self) -> wireql::Out {{\n            match self {{", u.name);
        for (vid, st) in &u.variants {
            let _ = writeln!(o, "                Self::{}(x) => wireql::Out::Union({vid}, ::std::boxed::Box::new(x)),", s.structs[*st].name);
        }
        let _ = writeln!(o, "            }}\n        }}\n    }}\n");
    }

    // Entry point and the adapter from the typed trait to the dynamic executor.
    let _ = writeln!(
        o,
        "    /// Decode a request, resolve it and encode the response.
    pub async fn execute<R: Resolvers>(resolvers: &R, request: &[u8]) -> ::std::vec::Vec<u8> {{
        let adapter = Adapter(resolvers);
        wireql::execute(super::schema(), &adapter, request).await
    }}

    /// Run a subscription: one encoded response per event. Any other
    /// request is answered once, so a streaming transport can use this
    /// for everything.
    pub fn subscribe<R: Resolvers + 'static>(resolvers: ::std::sync::Arc<R>, request: &[u8]) -> wireql::BoxStream<'static, ::std::vec::Vec<u8>> {{
        wireql::subscribe(super::schema(), Adapter(resolvers), request)
    }}

    struct Adapter<H>(H);

    impl<R: Resolvers, H: ::std::ops::Deref<Target = R> + ::std::marker::Send + ::std::marker::Sync> wireql::Resolver for Adapter<H> {{
        fn resolve<'a>(
            &'a self,
            struct_index: usize,
            field_id: u32,
            parent: &'a (dyn ::std::any::Any + ::std::marker::Send + ::std::marker::Sync),
            args: ::std::vec::Vec<wireql::Value>,
        ) -> wireql::BoxFuture<'a, {RESULT}<wireql::Out, {STRING}>> {{
            ::std::boxed::Box::pin(async move {{
            let mut args = args.into_iter();
            match (struct_index, field_id) {{"
    );
    for (i, def) in s.structs.iter().enumerate() {
        for f in &def.fields {
            let _ = writeln!(o, "                ({i}, {}) => {{", f.id);
            let mut call = Vec::new();
            if !s.is_root(i) {
                let _ = writeln!(
                    o,
                    "                    let parent = parent.downcast_ref::<R::{}>().expect(\"wireql: parent value has the wrong type\");",
                    def.name
                );
                call.push("parent".to_string());
            }
            for (n, a) in f.args.iter().enumerate() {
                let _ = writeln!(
                    o,
                    "                    let a{n} = <{} as wireql::FromValue>::from_value(args.next().expect(\"wireql: missing argument\")).map_err(|e| e.to_string())?;",
                    leaf_type(s, &a.ty)
                );
                call.push(format!("a{n}"));
            }
            let _ = writeln!(o, "                    let value = self.0.{}({}).await?;", method_name(def, f), call.join(", "));
            let _ = writeln!(o, "                    {RESULT}::Ok({})", field_convert(s, i, &f.ty, "::<R>"));
            let _ = writeln!(o, "                }}");
        }
    }
    let _ = writeln!(
        o,
        "                _ => {RESULT}::Err(format!(\"no resolver for struct {{struct_index}} field {{field_id}}\")),
            }}
            }})
        }}
    }}
"
    );
    gen_typed_server(o, s, client);
    let _ = writeln!(o, "}}");
}

/// The per-type resolver API: one marker per field, `Types` to name the
/// value behind each struct, and `execute_with`.
fn gen_typed_server(o: &mut String, s: &Schema, client: bool) {
    const RESULT: &str = "::std::result::Result";
    const STRING: &str = "::std::string::String";
    let roots: Vec<&Struct> = s.structs.iter().enumerate().filter(|(i, _)| s.is_root(*i)).map(|(_, d)| d).collect();

    let _ = writeln!(
        o,
        "    /// Names the Rust type behind each schema struct. Implement it on your
    /// context type: the value every resolver receives as `ctx`.
    ///
    /// Each type needs a resolver for every field of its struct, from
    /// `#[derive(wireql::Object)]` or a `#[wireql::resolvers]` block.
    pub trait Types: ::std::marker::Sized + ::std::marker::Send + ::std::marker::Sync + 'static {{"
    );
    for (i, def) in s.structs.iter().enumerate() {
        if !s.is_root(i) {
            let _ = writeln!(o, "        /// The value behind schema struct `{0}`.\n        type {0}: {0}Fields<Self>;", def.name);
        }
    }
    let _ = writeln!(o, "    }}\n");

    // The type that stands for a schema struct in `on = ..`: the client's
    // struct when there is one.
    if !client {
        let _ = writeln!(o, "    /// Stand-ins for the schema structs, for `on = ..` in the resolver macros.\n    pub mod on {{");
        for def in &s.structs {
            let _ = writeln!(o, "        pub enum {} {{}}", def.name);
        }
        let _ = writeln!(o, "    }}\n");
    }
    let on = |name: &str| if client { format!("super::{name}") } else { format!("on::{name}") };

    for (i, def) in s.structs.iter().enumerate() {
        let m = module(&def.name);
        let me = on(&def.name);
        let mut named = String::new();
        let mut bounds = Vec::new();
        for f in &def.fields {
            let hash = field_hash(&f.name);
            let args = if f.args.is_empty() {
                "()".to_string()
            } else {
                let name = format!("{}{}Args", def.name, pascal(&f.name));
                let _ = writeln!(o, "    /// The arguments of `{}.{}`.\n    pub struct {name} {{", def.name, f.name);
                for a in &f.args {
                    let _ = writeln!(o, "        pub {}: {},", module(&a.name), leaf_type(s, &a.ty));
                }
                let _ = writeln!(o, "    }}\n");
                name
            };
            let _ = writeln!(
                o,
                "    impl<C: Types> wireql::FieldSpec<C, {hash}> for {me} {{\n        type Args = {args};\n        type Out = {};\n    }}",
                field_out(s, i, &f.ty, "C", "Of")
            );
            let _ = writeln!(o, "    impl wireql::NamedField<{hash}> for {me} {{}}");
            if f.ty.is_leaf() {
                let _ = writeln!(o, "    impl wireql::PlainAs<{}, {hash}> for {me} {{}}", leaf_type(s, &f.ty));
            } else {
                let _ = writeln!(o, "    impl<T> wireql::PlainAs<T, {hash}> for {me} {{}}");
            }
            // A named trait per field, so a missing resolver is reported by name.
            let trait_name = pascal(&f.name);
            let _ = writeln!(
                named,
                "        /// Has a resolver for `{0}.{1}`: `{2}`.
        pub trait {trait_name}<C: super::Types>: wireql::ResolveField<super::{me}, C, {hash}> {{}}
        impl<C: super::Types, T: wireql::ResolveField<super::{me}, C, {hash}>> {trait_name}<C> for T {{}}",
                def.name,
                f.name,
                schema_type(s, &f.ty)
            );
            bounds.push(format!("{m}::{trait_name}<C>"));
        }
        let _ = writeln!(o, "    /// One trait per field of `{}`.\n    pub mod {m} {{\n{named}    }}\n", def.name);
        let bounds = bounds.join(" + ");
        let _ = writeln!(
            o,
            "    /// A resolver for every field of `{0}`.
    pub trait {0}Fields<C: Types>: {bounds} {{}}
    impl<C: Types, T: {bounds}> {0}Fields<C> for T {{}}\n",
            def.name
        );
    }

    for u in &s.unions {
        let _ = writeln!(o, "    /// A value of schema union `{0}`, for [`Types`]-based resolvers.\n    pub enum {0}Of<C: Types> {{", u.name);
        for (_, st) in &u.variants {
            let _ = writeln!(o, "        {0}(C::{0}),", s.structs[*st].name);
        }
        let _ = writeln!(o, "    }}\n\n    impl<C: Types> {}Of<C> {{\n        fn into_out(self) -> wireql::Out {{\n            match self {{", u.name);
        for (vid, st) in &u.variants {
            let _ = writeln!(o, "                Self::{}(x) => wireql::Out::Union({vid}, ::std::boxed::Box::new(x)),", s.structs[*st].name);
        }
        let _ = writeln!(o, "            }}\n        }}\n    }}\n");
    }

    let root_bounds: String = roots.iter().map(|d| format!(" + {}Fields<C>", d.name)).collect();
    let _ = writeln!(
        o,
        "    /// Decode a request, resolve it with per-type resolvers and encode the
    /// response. `ctx` is handed to every resolver.
    pub async fn execute_with<C: Types{root_bounds}>(ctx: &C, request: &[u8]) -> ::std::vec::Vec<u8> {{
        let adapter = TypedAdapter(ctx);
        wireql::execute(super::schema(), &adapter, request).await
    }}

    /// Run a subscription with per-type resolvers: one encoded response per
    /// event. Any other request is answered once, so a streaming transport
    /// can use this for everything.
    pub fn subscribe_with<C: Types{root_bounds}>(ctx: ::std::sync::Arc<C>, request: &[u8]) -> wireql::BoxStream<'static, ::std::vec::Vec<u8>> {{
        wireql::subscribe(super::schema(), TypedAdapter(ctx), request)
    }}

    struct TypedAdapter<H>(H);

    impl<C: Types{root_bounds}, H: ::std::ops::Deref<Target = C> + ::std::marker::Send + ::std::marker::Sync> wireql::Resolver for TypedAdapter<H> {{
        fn resolve<'a>(
            &'a self,
            struct_index: usize,
            field_id: u32,
            parent: &'a (dyn ::std::any::Any + ::std::marker::Send + ::std::marker::Sync),
            args: ::std::vec::Vec<wireql::Value>,
        ) -> wireql::BoxFuture<'a, {RESULT}<wireql::Out, {STRING}>> {{
            ::std::boxed::Box::pin(async move {{
            let mut args = args.into_iter();
            match (struct_index, field_id) {{"
    );
    for (i, def) in s.structs.iter().enumerate() {
        for f in &def.fields {
            let _ = writeln!(o, "                ({i}, {}) => {{", f.id);
            let owner = if s.is_root(i) {
                let _ = writeln!(o, "                    let parent: &C = &self.0;");
                "C".to_string()
            } else {
                let _ = writeln!(
                    o,
                    "                    let parent = parent.downcast_ref::<C::{}>().expect(\"wireql: parent value has the wrong type\");",
                    def.name
                );
                format!("C::{}", def.name)
            };
            if f.args.is_empty() {
                let _ = writeln!(o, "                    let field_args = ();");
            } else {
                let _ = writeln!(o, "                    let field_args = {}{}Args {{", def.name, pascal(&f.name));
                for a in &f.args {
                    let _ = writeln!(
                        o,
                        "                        {}: <{} as wireql::FromValue>::from_value(args.next().expect(\"wireql: missing argument\")).map_err(|e| e.to_string())?,",
                        module(&a.name),
                        leaf_type(s, &a.ty)
                    );
                }
                let _ = writeln!(o, "                    }};");
            }
            let _ = writeln!(
                o,
                "                    let value = <{owner} as wireql::ResolveField<{}, C, {}>>::resolve(parent, &self.0, field_args).await?;",
                on(&def.name),
                field_hash(&f.name)
            );
            let _ = writeln!(o, "                    {RESULT}::Ok({})", field_convert(s, i, &f.ty, "Of::<C>"));
            let _ = writeln!(o, "                }}");
        }
    }
    let _ = writeln!(
        o,
        "                _ => {RESULT}::Err(format!(\"no resolver for struct {{struct_index}} field {{field_id}}\")),
            }}
            }})
        }}
    }}"
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names() {
        assert_eq!(snake("createPost"), "create_post");
        assert_eq!(snake("SearchResult"), "search_result");
        assert_eq!(pascal("createPost"), "CreatePost");
        assert_eq!(pascal("created_at"), "CreatedAt");
        assert_eq!(ident("type"), "r#type");
        assert_eq!(ident("self"), "self_");
    }

    #[test]
    fn generates_something() {
        let code = generate("struct A { 1: x u32 } query { 1: a A }").unwrap();
        assert!(code.contains("pub mod a {"));
        assert!(code.contains("fn query_a(&self)"));
        assert!(Config::new().server(false).generate("query { 1: x u32 }").unwrap().find("pub mod server").is_none());
    }
}
