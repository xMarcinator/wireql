//! Input values in requests: encoding, decoding, the text form, and what a
//! decoder must reject.

use wireql_core::{FieldSel, Op, Request, Schema, Sub, Value};

fn schema() -> Schema {
    Schema::parse(
        "input Tag { 1: name string, 2: weight u32 = 1 }
         input NewPost { 1: title string, 2: body string = \"\", 3: tags [Tag], 4: note string? }
         mutation { 1: create(1: post NewPost) u32 }",
    )
    .unwrap()
}

fn request(post: Value) -> Request {
    Request { op: Op::Mutation, selection: vec![FieldSel { id: 1, args: vec![(1, post)], sub: Sub::None }] }
}

fn tag(name: &str) -> Value {
    Value::Input(vec![(1, Value::Str(name.into()))])
}

fn text(s: &str) -> Value {
    Value::Str(s.into())
}

#[test]
fn round_trip_and_text() {
    let schema = schema();
    let req = request(Value::Input(vec![(1, text("Hi")), (3, Value::List(vec![tag("a"), tag("b")])), (4, Value::Null)]));
    let bytes = req.encode(&schema).unwrap();
    // version, op, 1 field, field 1, 1 arg, arg 1, then the input:
    // 3 pairs; 1 = "Hi"; 3 = list of 2 inputs with one pair each; 4 = absent.
    assert_eq!(bytes, [1, 1, 1, 1, 1, 1, 3, 1, 2, b'H', b'i', 3, 2, 1, 1, 1, b'a', 1, 1, 1, b'b', 4, 0]);
    assert_eq!(Request::decode(&schema, &bytes).unwrap(), req);
    assert_eq!(
        req.to_text(&schema).unwrap(),
        r#"mutation { create(post: {title: "Hi", tags: [{name: "a"}, {name: "b"}], note: null}) }"#
    );
}

#[test]
fn encode_rejects_invalid_inputs() {
    let schema = schema();
    let none = || Value::List(vec![]);
    let cases = [
        (Value::Input(vec![(3, none())]), "missing required field `title`"),
        (Value::Input(vec![(1, text("x")), (3, none()), (9, Value::Null)]), "no field with id 9"),
        (Value::Input(vec![(3, none()), (1, text("x"))]), "ascending id order"),
        (Value::Input(vec![(1, text("x")), (1, text("y")), (3, none())]), "ascending id order"),
        (Value::Input(vec![(1, Value::UInt(1)), (3, none())]), "field `title` of input `NewPost`"),
        (Value::Input(vec![(1, text("x")), (3, Value::List(vec![Value::Input(vec![])]))]), "missing required field `name`"),
        (text("not an input"), "does not fit"),
    ];
    for (value, want) in cases {
        let err = request(value.clone()).encode(&schema).expect_err("should be rejected").to_string();
        assert!(err.contains(want), "{value:?}: got `{err}`, want `{want}`");
    }
}

#[test]
fn decode_rejects_invalid_inputs() {
    let schema = schema();
    // Everything up to and including the argument id.
    let head = [1u8, 1, 1, 1, 1, 1];
    let cases: [(&[u8], &str); 7] = [
        (&[1, 9, 0], "no field with id 9"),
        (&[2, 3, 0, 1, 1, b'x'], "ascending id order"),
        (&[2, 1, 1, b'x', 1, 1, b'y'], "ascending id order"),
        (&[1, 3, 0], "missing required field `title`"),
        // Claims 200 pairs with 2 bytes left.
        (&[200, 1, 1, 0], "exceeds the remaining input"),
        // A list of 250 tags with nothing behind it.
        (&[2, 1, 1, b'x', 3, 250, 1], "exceeds the remaining input"),
        // Cut off in the middle of a string.
        (&[1, 1, 5, b'x'], "exceeds the remaining input"),
    ];
    for (tail, want) in cases {
        let bytes = [&head[..], tail].concat();
        let err = Request::decode(&schema, &bytes).expect_err("should be rejected").to_string();
        assert!(err.contains(want), "{tail:?}: got `{err}`, want `{want}`");
    }
}
