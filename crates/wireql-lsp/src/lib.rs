//! Language server for wireql schema files.
//!
//! The analysis is plain functions over the text of one file
//! ([`diagnostics`], [`completions`], [`hover`], [`definition`]); [`serve`]
//! wraps them in the Language Server Protocol.
//!
//! Diagnostics come from the same parser the code generator uses, so the
//! editor shows exactly the error a build would stop on. That parser stops
//! at the first error, so there is at most one diagnostic per file.

mod server;

pub use server::serve;

use wireql_schema::syntax::{analyze, lex, DeclKind, Span, Tok, Token};

/// A position as the protocol counts it: zero-based line, and UTF-16 code
/// units into that line.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Position {
    pub line: u32,
    pub character: u32,
}

/// The position of a byte offset.
pub fn position_of(text: &str, offset: usize) -> Position {
    let offset = offset.min(text.len());
    let line_start = text[..offset].rfind('\n').map_or(0, |i| i + 1);
    Position {
        line: text[..offset].bytes().filter(|b| *b == b'\n').count() as u32,
        character: text[line_start..offset].encode_utf16().count() as u32,
    }
}

/// The byte offset of a position. Positions past the end of a line or of
/// the text are clamped.
pub fn offset_of(text: &str, position: Position) -> usize {
    let mut line_start = 0;
    for _ in 0..position.line {
        match text[line_start..].find('\n') {
            Some(i) => line_start += i + 1,
            None => return text.len(),
        }
    }
    let line_end = text[line_start..].find('\n').map_or(text.len(), |i| line_start + i);
    let mut units = 0;
    for (i, c) in text[line_start..line_end].char_indices() {
        if units >= position.character {
            return line_start + i;
        }
        units += c.len_utf16() as u32;
    }
    line_end
}

/// An error to show in the editor.
#[derive(Debug, Clone, PartialEq)]
pub struct Diagnostic {
    pub start: Position,
    pub end: Position,
    pub message: String,
}

/// The errors in a schema file: none when it is valid, otherwise the first.
pub fn diagnostics(text: &str) -> Vec<Diagnostic> {
    // An empty file is a file someone has not started on, not a mistake.
    if text.trim().is_empty() {
        return Vec::new();
    }
    analyze(text)
        .error
        .map(|e| {
            // An error at the very end (something is missing) gets one
            // character of width, or editors show nothing.
            let end = if e.span.end > e.span.start { e.span.end } else { text.len().min(e.span.end + 1) };
            let start = if end > e.span.start { e.span.start } else { e.span.start.saturating_sub(1) };
            Diagnostic { start: position_of(text, start), end: position_of(text, end), message: e.message }
        })
        .into_iter()
        .collect()
}

/// What a completion item is, so the editor can pick an icon.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CompletionKind {
    Keyword,
    Scalar,
    Type,
    /// The next unused id.
    Id,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Completion {
    pub label: String,
    pub kind: CompletionKind,
    pub detail: String,
}

const ITEM_KEYWORDS: [(&str, &str); 7] = [
    ("struct", "a type with fields"),
    ("enum", "a set of named values"),
    ("union", "one of several structs"),
    ("input", "a struct-shaped argument"),
    ("query", "the read root"),
    ("mutation", "the write root"),
    ("subscription", "the root of streams"),
];

const SCALARS: [&str; 9] = ["bool", "i32", "i64", "u32", "u64", "f32", "f64", "string", "bytes"];

/// What can be written at byte `offset`.
///
/// Works on the tokens before the cursor rather than on a parsed file,
/// because a file being typed is usually not valid at that moment.
pub fn completions(text: &str, offset: usize) -> Vec<Completion> {
    let offset = offset.min(text.len());
    let (mut before, _) = lex(&text[..offset]);
    // A word the cursor is still inside of is what is being completed.
    if before.last().is_some_and(|t| t.span.end == offset && matches!(t.tok, Tok::Ident(_) | Tok::Num(_))) {
        before.pop();
    }
    // Inside a comment or a string nothing is completed.
    let line_start = text[..offset].rfind('\n').map_or(0, |i| i + 1);
    if in_comment_or_string(&text[line_start..offset]) {
        return Vec::new();
    }

    // The brackets the cursor is inside of, and the item it belongs to.
    let mut open: Vec<(char, usize)> = Vec::new();
    let mut item = "";
    for (i, t) in before.iter().enumerate() {
        match &t.tok {
            Tok::Ident(word) if open.is_empty() && ITEM_KEYWORDS.iter().any(|(k, _)| k == word) => item = word.as_str(),
            Tok::P(c @ ('{' | '(' | '[')) => open.push((*c, i)),
            Tok::P('}' | ')' | ']') => {
                open.pop();
            }
            _ => {}
        }
    }

    let Some(&(bracket, opened_at)) = open.last() else {
        // Top level. After `struct` and friends comes a new name: nothing to offer.
        return match before.last().map(|t| &t.tok) {
            Some(Tok::Ident(word)) if ["struct", "enum", "union", "input"].contains(&word.as_str()) => Vec::new(),
            _ => ITEM_KEYWORDS
                .iter()
                .map(|(word, what)| Completion { label: word.to_string(), kind: CompletionKind::Keyword, detail: what.to_string() })
                .collect(),
        };
    };

    // Arguments and input fields take values a client can send; fields
    // return values a server builds.
    let sendable = item == "input" || open.iter().any(|(c, _)| *c == '(');
    let types = || type_completions(text, item, sendable);

    let tail: Vec<&Tok> = before.iter().rev().take(3).map(|t| &t.tok).collect();
    match (bracket, tail.as_slice()) {
        ('[', _) => types(),
        // `1:` is followed by a name, which is new; in a union, by a struct.
        (_, [Tok::P(':'), ..]) if item == "union" => types(),
        (_, [Tok::P(':'), ..]) => Vec::new(),
        (_, [Tok::P('='), ..]) => ["true", "false", "null"]
            .iter()
            .map(|word| Completion { label: word.to_string(), kind: CompletionKind::Keyword, detail: "default value".to_string() })
            .collect(),
        // `1: name` is followed by the type, except where the name is all there is.
        (_, [Tok::Ident(_), Tok::P(':'), Tok::Num(_)]) if item != "enum" && item != "union" => types(),
        // `1: name(..)` is followed by the field's type.
        (_, [Tok::P(')'), ..]) => types(),
        _ => {
            let used = before[opened_at..].windows(2).filter_map(|pair| match (&pair[0].tok, &pair[1].tok) {
                (Tok::Num(n), Tok::P(':')) => n.parse::<u32>().ok(),
                _ => None,
            });
            // Ids of nested argument lists are not this list's ids.
            let next = match bracket {
                '{' => ids_at_depth(&before[opened_at..]).into_iter().max().unwrap_or(0) + 1,
                _ => used.max().unwrap_or(0) + 1,
            };
            vec![Completion { label: format!("{next}: "), kind: CompletionKind::Id, detail: "next free id".to_string() }]
        }
    }
}

/// The ids declared directly inside the bracket that `tokens` starts with.
fn ids_at_depth(tokens: &[Token]) -> Vec<u32> {
    let mut depth = 0;
    let mut ids = Vec::new();
    for pair in tokens.windows(2) {
        match (&pair[0].tok, &pair[1].tok) {
            (Tok::P('{' | '(' | '['), _) => depth += 1,
            (Tok::P('}' | ')' | ']'), _) => depth -= 1,
            (Tok::Num(n), Tok::P(':')) if depth == 1 => ids.extend(n.parse::<u32>().ok()),
            _ => {}
        }
    }
    ids
}

fn in_comment_or_string(line_before_cursor: &str) -> bool {
    let mut in_string = false;
    let mut chars = line_before_cursor.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\\' if in_string => {
                chars.next();
            }
            '"' => in_string = !in_string,
            '/' if !in_string && chars.peek() == Some(&'/') => return true,
            _ => {}
        }
    }
    in_string
}

/// The types that fit: scalars, and the declarations of the right kinds.
fn type_completions(text: &str, item: &str, sendable: bool) -> Vec<Completion> {
    let (tokens, _) = lex(text);
    let mut out = Vec::new();
    if item != "union" {
        out.extend(SCALARS.iter().map(|s| Completion { label: s.to_string(), kind: CompletionKind::Scalar, detail: "scalar".to_string() }));
    }
    // Declared names are read off the tokens, so they are found in a file
    // that does not parse.
    for pair in tokens.windows(2) {
        let (Tok::Ident(keyword), Tok::Ident(name)) = (&pair[0].tok, &pair[1].tok) else { continue };
        let fits = match (keyword.as_str(), item, sendable) {
            ("struct", "union", _) => true,
            (_, "union", _) => false,
            ("enum", _, _) => true,
            ("input", _, true) => true,
            ("struct" | "union", _, false) => true,
            _ => false,
        };
        if fits && !out.iter().any(|c: &Completion| c.label == *name) {
            out.push(Completion { label: name.clone(), kind: CompletionKind::Type, detail: keyword.clone() });
        }
    }
    out
}

/// The declaration a name at `offset` refers to: its name's span and the
/// span of the whole item.
fn target(text: &str, offset: usize) -> Option<(Span, Span)> {
    let outline = analyze(text).outline;
    let named = |name: &str| {
        outline
            .decls
            .iter()
            .find(|d| d.name == name && !matches!(d.kind, DeclKind::Query | DeclKind::Mutation | DeclKind::Subscription))
            .map(|d| (d.name_span, d.span))
    };
    if let Some(reference) = outline.refs.iter().find(|r| r.span.contains(offset)) {
        return named(&reference.name).or_else(|| declared_in_tokens(text, &reference.name));
    }
    if let Some(decl) = outline.decls.iter().find(|d| d.name_span.contains(offset)) {
        return Some((decl.name_span, decl.span));
    }

    // The outline stops at the first item that does not parse. From there
    // on, go by the tokens: a name in type position that some item declares.
    let (tokens, _) = lex(text);
    let i = tokens.iter().position(|t| t.span.contains(offset) && matches!(t.tok, Tok::Ident(_)))?;
    let Tok::Ident(name) = &tokens[i].tok else { return None };
    // After `:` comes a field name, and after a keyword the name being declared.
    match i.checked_sub(1).map(|before| &tokens[before].tok) {
        Some(Tok::P(':')) => None,
        Some(Tok::Ident(word)) if ["struct", "enum", "union", "input"].contains(&word.as_str()) => None,
        _ => named(name).or_else(|| declared_in_tokens(text, name)),
    }
}

/// A declaration of `name` found in the tokens alone: its name's span, and
/// `keyword Name` as the item, since where the item ends is not known.
fn declared_in_tokens(text: &str, name: &str) -> Option<(Span, Span)> {
    let (tokens, _) = lex(text);
    tokens.windows(2).find_map(|pair| match (&pair[0].tok, &pair[1].tok) {
        (Tok::Ident(keyword), Tok::Ident(declared))
            if declared == name && ["struct", "enum", "union", "input"].contains(&keyword.as_str()) =>
        {
            Some((pair[1].span, Span { start: pair[0].span.start, end: pair[1].span.end }))
        }
        _ => None,
    })
}

/// Markdown describing the type named at `offset`: its declaration.
/// Nothing for scalars, unknown names and anything that is not a type name.
pub fn hover(text: &str, offset: usize) -> Option<String> {
    let (_, item) = target(text, offset)?;
    Some(format!("```wql\n{}\n```", &text[item.start..item.end]))
}

/// Where the type named at `offset` is declared: the range of its name.
pub fn definition(text: &str, offset: usize) -> Option<(Position, Position)> {
    let (name, _) = target(text, offset)?;
    Some((position_of(text, name.start), position_of(text, name.end)))
}
