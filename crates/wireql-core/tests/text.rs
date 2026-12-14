use wireql_core::{FieldError, FieldSel, Op, Request, Response, Schema, Sub, Value};

fn schema() -> Schema {
    Schema::parse(
        r#"
enum Role { 1: admin  2: member }
input Filter { 1: role Role?  2: minPosts u32 = 0  3: tags [string]? }
struct User { 1: id u64  2: name string  3: email string?  4: posts(1: first u32 = 10) [Post] }
struct Post { 1: title string  2: author User }
union Hit { 1: User  2: Post }
query {
  1: user(1: id u64) User?
  2: users(1: filter Filter?) [User]
  3: search(1: text string) [Hit]
  4: echo(1: a i32, 2: b i64, 3: c f32, 4: d f64, 5: e bool, 6: f bytes, 7: g Role, 8: h [i32?]) bool
}
mutation { 1: rename(1: id u64, 2: name string) User }
subscription { 1: joined(1: role Role?) User  2: ticks u32 }
"#,
    )
    .unwrap()
}

/// Text → request → text gives the same text, and the same bytes both ways.
fn round_trip(text: &str) -> Request {
    let s = schema();
    let request = Request::parse(&s, text).unwrap_or_else(|e| panic!("{text}: {e}"));
    assert_eq!(request.to_text(&s).unwrap(), text);
    assert_eq!(Request::decode(&s, &request.encode(&s).unwrap()).unwrap(), request);
    request
}

#[test]
fn printed_requests_parse_back() {
    round_trip("query { user(id: 1) { name posts(first: 2) { title author { id } } } }");
    round_trip("query { users { id } users(filter: null) { id } }");
    round_trip(r#"query { users(filter: {role: admin, minPosts: 3, tags: ["a", "b \"c\"\n"]}) { name email } }"#);
    round_trip(r#"query { search(text: "rust") { on User { name } on Post { title } } }"#);
    round_trip(r#"query { search(text: "") { on Post { } } }"#);
    round_trip(r#"mutation { rename(id: 18446744073709551615, name: "Åse ✓") { name } }"#);
    round_trip("query { echo(a: -5, b: -9223372036854775808, c: 1.5, d: -0.25, e: true, f: 0x00ff10, g: member, h: [1, null, -3]) }");
    round_trip("query { echo(a: 0, b: 0, c: inf, d: 1e300, e: false, f: 0x, g: admin, h: []) }");
    round_trip("subscription { joined(role: admin) { name } }");
    round_trip("subscription { ticks }");
}

#[test]
fn parsing_gives_the_expected_tree() {
    let request = round_trip("query { user(id: 7) { name } }");
    assert_eq!(
        request,
        Request {
            op: Op::Query,
            selection: vec![FieldSel {
                id: 1,
                args: vec![(1, Value::UInt(7))],
                sub: Sub::Object(vec![FieldSel { id: 2, args: vec![], sub: Sub::None }]),
            }],
        }
    );
}

#[test]
fn free_form_text_is_accepted() {
    let s = schema();
    let text = "
        // who is user 1?
        query {
          user(id: 1,) { name, email }   // commas are optional
          users(filter: { tags: [\"x\"], role: member }) { id }
        }";
    let request = Request::parse(&s, text).unwrap();
    // Input fields may come in any order; the tree has them by ascending id.
    assert_eq!(
        request.to_text(&s).unwrap(),
        r#"query { user(id: 1) { name email } users(filter: {role: member, tags: ["x"]}) { id } }"#
    );
    // NaN has no equal, so it is checked on its own.
    let nan = Request::parse(&s, "query { echo(a: 1, b: 2, c: NaN, d: 0, e: true, f: 0x, g: #2, h: []) }").unwrap();
    assert!(matches!(nan.selection[0].args[2], (3, Value::F32(f)) if f.is_nan()));
    assert_eq!(nan.selection[0].args[6], (7, Value::Enum(2)));
}

#[test]
fn mistakes_are_reported_where_they_are() {
    let s = schema();
    let cases = [
        ("select { }", "line 1, column 1: expected `query`, `mutation` or `subscription`, found `select`"),
        ("query { nope }", "line 1, column 9: `Query` has no field `nope`"),
        ("query {\n  user(id: 1) { name\n", "line 3, column 1: expected a field name or `}`, found the end of the text"),
        ("query { user(uid: 1) { name } }", "line 1, column 14: `Query.user` has no argument `uid`"),
        ("query { user(id: -1) { name } }", "line 1, column 18: expected a whole number from 0 that fits u64, found `-1`"),
        ("query { user(id: 1) }", "line 1, column 21: expected `{`, found `}`"),
        ("query { user(id: 1) { name { x } } }", "line 1, column 28: `User.name` is a plain value and takes no selection"),
        ("query { users(filter: {role: boss}) { id } }", "line 1, column 30: enum `Role` has no value `boss`; it has admin, member"),
        ("query { users(filter: {rank: 1}) { id } }", "line 1, column 24: input `Filter` has no field `rank`"),
        ("query { search(text: \"a\") { name } }", "line 1, column 29: expected `on <variant> { .. }`: `Query.search` is a union"),
        ("query { search(text: \"a\") { on Role { } } }", "line 1, column 32: union `Hit` has no variant `Role`"),
        ("query { search(text: \"abc) { on User { id } } }", "unterminated string"),
        ("query { user(id: 1) { name } } trailing", "line 1, column 32: unexpected text after the request"),
        // Found by the same checks a binary request goes through.
        ("query { user { name } }", "`Query.user` is missing required argument `id`"),
        ("query { user(id: 1, id: 2) { name } }", "argument `id` of `Query.user` is given twice"),
        ("query { user(id: 1) { } }", "empty selection on `User`"),
        ("query { users(filter: {role: null, minPosts: null}) { id } }", "line 1, column 46: expected a whole number from 0 that fits u32, found `null`"),
        ("subscription { ticks ticks }", "a subscription selects exactly one field, found 2"),
    ];
    for (text, want) in cases {
        let error = Request::parse(&s, text).expect_err(text).to_string();
        assert!(error.contains(want), "{text}\n  got:  {error}\n  want: {want}");
    }
    let no_roots = Schema::parse("struct A { 1: x u32 }").unwrap();
    assert_eq!(Request::parse(&no_roots, "query { x }").unwrap_err().to_string(), "the schema declares no `query` block");
}

#[test]
fn subscriptions_take_one_field_on_the_wire() {
    let s = schema();
    let one = Request::parse(&s, "subscription { ticks }").unwrap();
    let bytes = one.encode(&s).unwrap();
    assert!(Request::is_subscription(&bytes));
    assert!(!Request::is_subscription(&Request::parse(&s, "query { users { id } }").unwrap().encode(&s).unwrap()));
    assert!(!Request::is_subscription(&[]));

    let two = Request { op: Op::Subscription, selection: vec![one.selection[0].clone(), one.selection[0].clone()] };
    assert!(two.encode(&s).unwrap_err().to_string().contains("exactly one field"));
    // The same request, hand-made on the wire: version, op, two fields with id 2.
    assert!(Request::decode(&s, &[1, 2, 2, 2, 2]).unwrap_err().to_string().contains("exactly one field"));
}

#[test]
fn responses_print_with_field_names() {
    let s = schema();
    let request = Request::parse(
        &s,
        r#"query { user(id: 1) { name email posts { title } } search(text: "x") { on User { name email } } users { id } }"#,
    )
    .unwrap();
    let user = |name: &str| Value::Object(vec![Value::Str(name.into()), Value::Null]);
    let response = Response {
        data: Some(Value::Object(vec![
            Value::Object(vec![
                Value::Str("Ada".into()),
                Value::Null,
                Value::List(vec![Value::Object(vec![Value::Str("Why \"Rust\"".into())])]),
            ]),
            Value::List(vec![Value::Union(1, Box::new(user("Linus"))), Value::Union(0, Box::new(Value::Null))]),
            Value::List(vec![]),
        ])),
        errors: vec![
            FieldError { path: vec![0, 1], message: "email is private".into() },
            FieldError { path: vec![0, 2, 0, 0], message: "no title".into() },
            FieldError { path: vec![1, 0, 1], message: "hidden".into() },
            FieldError { path: vec![1, 1, 0], message: "behind an unselected variant".into() },
        ],
    };
    // The text is checked against a response that really encodes.
    Response::decode(&s, &request, &response.encode(&s, &request).unwrap()).unwrap();
    assert_eq!(
        response.to_text(&s, &request).unwrap(),
        r#"{ user: { name: "Ada", email: null, posts: [{ title: "Why \"Rust\"" }] }, search: [User { name: "Linus", email: null }, unknown], users: [] }
error at user.email: email is private
error at user.posts[0].title: no title
error at search[0].email: hidden
error at search[1].0: behind an unselected variant"#
    );
    assert_eq!(Response::failure("no such user").to_text(&s, &request).unwrap(), "failed\nerror: no such user");
}
