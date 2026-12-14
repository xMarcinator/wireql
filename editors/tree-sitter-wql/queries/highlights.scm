; Highlighting for wireql schema files.

(comment) @comment

["struct" "enum" "union" "input" "query" "mutation" "subscription"] @keyword

(scalar_type) @type.builtin
(type_identifier) @type

(field name: (identifier) @property)
(input_field name: (identifier) @property)
(argument name: (identifier) @variable.parameter)
(enum_value name: (identifier) @constant)
(enum_literal) @constant

; The numeric ids that go on the wire.
(id) @attribute

(number) @number
(string) @string
(escape_sequence) @string.escape
(boolean) @boolean
(null) @constant.builtin

["?" "="] @operator
[":" ","] @punctuation.delimiter
["{" "}" "(" ")" "[" "]"] @punctuation.bracket
