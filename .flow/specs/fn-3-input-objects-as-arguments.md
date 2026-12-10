# Input objects as arguments

## Goal & Context

Arguments can only be scalars, enums and lists of them, so `createPost` takes a flat argument list.
This spec adds struct-typed arguments ("inputs") so a mutation can take one object.

## Architecture & Data Models

- New schema item `input`, with numbered fields like a struct but no arguments, and leaf or input field types only:

```
input NewPost {
  1: authorId u64
  2: title    string
  3: body     string = ""
  4: tags     [string] = []
}
mutation { 1: createPost(1: post NewPost) Post }
```

- **Wire:** an input value is encoded like an argument list: a count, then `(field id, value)` pairs in ascending id order. Fields with a default or a nullable type may be omitted. Decoding is schema-directed as today.
- **Rust:** one generated struct per input, shared by client and server, with `new(<required fields>)` and a setter per optional field, mirroring how optional arguments work on selectors.
- Inputs may nest and appear in lists. Recursive inputs are rejected by the schema.

## Acceptance Criteria

- **R1:** `.wql` parses `input` and accepts inputs as argument and input-field types. Errors: input used as an output field type; struct or union used inside an input; recursive input; duplicate ids or names; default on an input-typed field other than omission.
- **R2:** Requests carrying inputs round-trip through encode, decode and the text form. Errors on decode: unknown field id, duplicate or descending ids, missing required field, count larger than remaining bytes, nesting beyond the depth limit.
- **R3:** Generated client code builds an input with required fields in `new` and optional ones as setters; generated server code hands the resolver the same struct with defaults applied. Errors: omitting a required field is a compile error (it is a `new` parameter).
- **R4:** `#[wireql::schema]` accepts an input declared in Rust and exports the matching `.wql`. Errors (compile time): missing id, non-input field type.
- **R5:** The example's `createPost` takes an input and README describes inputs and their wire encoding. No error surface.

## Early proof point

Task fn-3-input-objects-as-arguments.1 validates the wire encoding and its decode limits. If it fails, re-evaluate before touching codegen.

## Boundaries

- No input unions and no variables: requests are built in code, so values are always inline.
- No wire version bump: inputs only add a new argument kind that old schemas never contain.

## Quick commands

```bash
cargo test -p wireql-schema -p wireql-core && cargo test -p wireql-example
```
