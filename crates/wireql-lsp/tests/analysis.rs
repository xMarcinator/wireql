use wireql_lsp::{completions, definition, diagnostics, hover, offset_of, position_of, CompletionKind, Position};

/// Split `text` at the `|` marking the cursor.
fn cursor(text: &str) -> (String, usize) {
    let offset = text.find('|').expect("a | marks the cursor");
    (text.replacen('|', "", 1), offset)
}

fn labels(text: &str) -> Vec<String> {
    let (text, offset) = cursor(text);
    completions(&text, offset).into_iter().map(|c| c.label).collect()
}

const SCHEMA: &str = "enum Role { 1: admin  2: member }
struct User { 1: id u64  2: role Role  3: posts(1: first u32 = 10) [Post] }
struct Post { 1: title string  2: author User }
union Hit { 1: User  2: Post }
input Filter { 1: role Role? }
query { 1: search(1: filter Filter) [Hit] }
";

#[test]
fn valid_and_empty_files_have_no_diagnostics() {
    assert!(diagnostics(SCHEMA).is_empty());
    assert!(diagnostics("").is_empty());
    assert!(diagnostics("  \n// just a comment\n").is_empty());
}

#[test]
fn diagnostics_cover_the_offending_text() {
    let text = "// größe ✓\nstruct A {\n  1: x Nope\n}";
    let found = diagnostics(text);
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].message, "unknown type `Nope`");
    assert_eq!((found[0].start, found[0].end), (Position { line: 2, character: 7 }, Position { line: 2, character: 11 }));

    // Something missing at the end still has a visible range.
    let found = diagnostics("struct A { 1: x u32");
    assert_eq!(found.len(), 1);
    assert!(found[0].end.character > found[0].start.character);
}

#[test]
fn positions_count_utf16_units() {
    let text = "a\n𝄞é x";
    let x = text.find('x').unwrap();
    // 𝄞 is two UTF-16 units, é one.
    assert_eq!(position_of(text, x), Position { line: 1, character: 4 });
    assert_eq!(offset_of(text, Position { line: 1, character: 4 }), x);
    // Past the end of a line or of the text: clamped.
    assert_eq!(offset_of(text, Position { line: 0, character: 99 }), 1);
    assert_eq!(offset_of(text, Position { line: 9, character: 0 }), text.len());
}

#[test]
fn top_level_offers_item_keywords() {
    assert_eq!(labels("|"), ["struct", "enum", "union", "input", "query", "mutation", "subscription"]);
    assert_eq!(labels("struct A { 1: x u32 }\nst|").len(), 7);
    // After the keyword comes a new name.
    assert!(labels("struct |").is_empty());
}

#[test]
fn type_position_offers_the_types_that_fit() {
    // A field: scalars, enums, structs and unions, but no inputs.
    let field = labels(&format!("{SCHEMA}struct New {{ 1: x |"));
    assert!(field.contains(&"u64".to_string()) && field.contains(&"Role".to_string()));
    assert!(field.contains(&"User".to_string()) && field.contains(&"Hit".to_string()));
    assert!(!field.contains(&"Filter".to_string()));

    // An argument: scalars, enums and inputs, but nothing a server builds.
    let arg = labels(&format!("{SCHEMA}struct New {{ 1: x(1: a |"));
    assert!(arg.contains(&"string".to_string()) && arg.contains(&"Role".to_string()) && arg.contains(&"Filter".to_string()));
    assert!(!arg.contains(&"User".to_string()) && !arg.contains(&"Hit".to_string()));

    // After the argument list, the field's own type.
    assert!(labels(&format!("{SCHEMA}struct New {{ 1: x(1: a u32) |")).contains(&"User".to_string()));
    // Inside a list, while a word is being typed.
    assert!(labels(&format!("{SCHEMA}struct New {{ 1: x [Po|")).contains(&"Post".to_string()));
    // An input field.
    let input = labels(&format!("{SCHEMA}input More {{ 1: x |"));
    assert!(input.contains(&"Filter".to_string()) && !input.contains(&"User".to_string()));
    // A union variant: structs only.
    assert_eq!(labels(&format!("{SCHEMA}union More {{ 1: |")), ["User", "Post"]);
}

#[test]
fn types_are_found_in_a_file_that_does_not_parse() {
    let got = labels("struct Broken { 1: x }\nstruct Later { 1: y u32 }\nquery { 1: all [|");
    assert!(got.contains(&"Broken".to_string()) && got.contains(&"Later".to_string()));
}

#[test]
fn next_free_id_is_offered_where_an_id_goes() {
    let next = |text: &str| {
        let (text, offset) = cursor(text);
        let all = completions(&text, offset);
        assert_eq!(all.len(), 1, "{text}");
        assert_eq!(all[0].kind, CompletionKind::Id);
        all[0].label.clone()
    };
    assert_eq!(next("struct A { | }"), "1: ");
    assert_eq!(next("struct A { 1: x u32  4: y u32\n  | }"), "5: ");
    // The ids of an argument list are its own.
    assert_eq!(next("struct A { 1: x(1: a u32, 2: b u32, 9: c u32) u32  | }"), "2: ");
    assert_eq!(next("struct A { 7: x(1: a u32, | "), "2: ");
    assert_eq!(next("enum E { 1: a  2: b | }"), "3: ");
}

#[test]
fn nothing_is_offered_in_names_comments_and_strings() {
    assert!(labels("struct A { 1: |").is_empty());
    assert!(labels("struct A { 1: x u32 // a |").is_empty());
    assert!(labels("struct A { 1: x(1: s string = \"a |").is_empty());
    assert_eq!(labels("struct A { 1: x(1: b bool = |"), ["true", "false", "null"]);
}

#[test]
fn hover_shows_the_declaration() {
    let at = |needle: &str| SCHEMA.find(needle).unwrap() + needle.len() - 2;
    // On a reference.
    assert_eq!(hover(SCHEMA, at("2: role Role")).unwrap(), "```wql\nenum Role { 1: admin  2: member }\n```");
    assert!(hover(SCHEMA, at("[Post]") - 1).unwrap().contains("struct Post {"));
    assert!(hover(SCHEMA, at("filter Filter")).unwrap().contains("input Filter {"));
    // On a union variant and on a declaration's own name.
    assert!(hover(SCHEMA, at("union Hit { 1: User")).unwrap().contains("struct User {"));
    assert!(hover(SCHEMA, at("union Hit")).unwrap().contains("union Hit {"));
    // Scalars, field names and punctuation have nothing to show.
    assert_eq!(hover(SCHEMA, at("1: id u64")), None);
    assert_eq!(hover(SCHEMA, at("1: id")), None);
    assert_eq!(hover(SCHEMA, SCHEMA.find('{').unwrap()), None);
}

#[test]
fn definition_finds_the_declared_name() {
    let reference = SCHEMA.find("author User").unwrap() + "author U".len();
    let (start, end) = definition(SCHEMA, reference).unwrap();
    assert_eq!((start, end), (Position { line: 1, character: 7 }, Position { line: 1, character: 11 }));
    assert_eq!(definition(SCHEMA, SCHEMA.find("u64").unwrap()), None);

    // Still works when a later item is broken.
    let text = "struct A { 1: x u32 }\nstruct B { 1: a A }\nstruct C { 1: }";
    let (start, _) = definition(text, text.find("a A").unwrap() + 2).unwrap();
    assert_eq!(start, Position { line: 0, character: 7 });

    // A reference inside the broken item, to a type declared before and after it.
    let text = "struct A { 1: x u32 }\nstruct B { 1: a A  2: c C  3: }\nstruct C { 1: y u32 }";
    let (start, _) = definition(text, text.find("a A").unwrap() + 2).unwrap();
    assert_eq!(start, Position { line: 0, character: 7 });
    let (start, _) = definition(text, text.find("c C").unwrap() + 2).unwrap();
    assert_eq!(start, Position { line: 2, character: 7 });
    assert_eq!(hover(text, text.find("c C").unwrap() + 2).unwrap(), "```wql\nstruct C\n```");
    // Field names there are still not types.
    assert_eq!(definition("struct x { 1: y u32 }\nstruct B { 1: x u32  2: }", 36), None);
}
