/**
 * tree-sitter grammar for wireql schema files (`.wql`).
 *
 * Mirrors the parser in crates/wireql-schema/src/parser.rs. That parser is
 * the authority: this grammar exists for highlighting and structural
 * editing, and accepts the same files.
 */

/// <reference types="tree-sitter-cli/dsl" />
// @ts-check

module.exports = grammar({
  name: "wql",

  extras: ($) => [/\s/, $.comment],

  word: ($) => $.identifier,

  rules: {
    source_file: ($) => repeat($._definition),

    _definition: ($) =>
      choice(
        $.struct_definition,
        $.enum_definition,
        $.union_definition,
        $.input_definition,
        $.query_definition,
        $.mutation_definition,
        $.subscription_definition,
      ),

    struct_definition: ($) => seq("struct", field("name", $._type_identifier), field("body", $.field_list)),
    query_definition: ($) => seq("query", field("body", $.field_list)),
    mutation_definition: ($) => seq("mutation", field("body", $.field_list)),
    subscription_definition: ($) => seq("subscription", field("body", $.field_list)),

    enum_definition: ($) => seq("enum", field("name", $._type_identifier), "{", repeat($.enum_value), "}"),
    enum_value: ($) => seq(field("id", $.id), ":", field("name", $.identifier), optional(",")),

    union_definition: ($) => seq("union", field("name", $._type_identifier), "{", repeat($.union_variant), "}"),
    union_variant: ($) => seq(field("id", $.id), ":", field("type", $._type_identifier), optional(",")),

    input_definition: ($) => seq("input", field("name", $._type_identifier), "{", repeat($.input_field), "}"),
    input_field: ($) =>
      seq(
        field("id", $.id),
        ":",
        field("name", $.identifier),
        field("type", $._type),
        optional(seq("=", field("default", $._literal))),
        optional(","),
      ),

    field_list: ($) => seq("{", repeat($.field), "}"),
    field: ($) =>
      seq(
        field("id", $.id),
        ":",
        field("name", $.identifier),
        optional(field("arguments", $.arguments)),
        field("type", $._type),
        optional(","),
      ),

    arguments: ($) => seq("(", repeat($.argument), ")"),
    argument: ($) =>
      seq(
        field("id", $.id),
        ":",
        field("name", $.identifier),
        field("type", $._type),
        optional(seq("=", field("default", $._literal))),
        optional(","),
      ),

    _type: ($) => choice($.nullable_type, $._non_null_type),
    nullable_type: ($) => seq($._non_null_type, "?"),
    _non_null_type: ($) => choice($.scalar_type, $._type_identifier, $.list_type),
    list_type: ($) => seq("[", $._type, "]"),
    scalar_type: (_) => choice("bool", "i32", "i64", "u32", "u64", "f32", "f64", "string", "bytes"),

    _literal: ($) => choice($.number, $.string, $.boolean, $.null, $.enum_literal),
    boolean: (_) => choice("true", "false"),
    null: (_) => "null",
    enum_literal: ($) => $.identifier,
    number: (_) => /-?\d[\d.]*/,
    string: ($) => seq('"', repeat(choice($.string_content, $.escape_sequence)), '"'),
    string_content: (_) => token.immediate(prec(1, /[^"\\\n]+/)),
    escape_sequence: (_) => token.immediate(/\\./),

    id: (_) => /\d+/,
    _type_identifier: ($) => alias($.identifier, $.type_identifier),
    identifier: (_) => /[A-Za-z_][A-Za-z0-9_]*/,
    comment: (_) => token(seq("//", /[^\n]*/)),
  },
});
