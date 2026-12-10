use wireql::{FieldSet, Request};
use wireql_example::schema::{self, mutation, post, query, search_result, server, user, NewPost, Role};
use wireql_example::Backend;

#[tokio::test]
async fn nested_selection_round_trip() {
    let backend = Backend::sample();
    let op = schema::query(query::user(
        1,
        (user::id(), user::name(), user::email(), user::role(), user::posts((post::title(), post::tags())).first(1)),
    ));
    let reply = op.decode(&server::execute_with(&backend, &op.encode().unwrap()).await).unwrap();
    assert!(reply.errors.is_empty());
    let (id, name, email, role, posts) = reply.data.expect("user 1 exists");
    assert_eq!(id, 1);
    assert_eq!(name, "Ada");
    assert_eq!(email.as_deref(), Some("ada@example.com"));
    assert_eq!(role, Role::Admin);
    assert_eq!(posts, vec![("Binary formats".to_string(), vec!["wire".to_string(), "rust".to_string()])]);
}

#[tokio::test]
async fn default_argument_and_missing_user() {
    let backend = Backend::sample();
    // `first` defaults to 10 on the server, so both of Ada's posts come back.
    let op = schema::query((query::user(1, user::posts(post::id())), query::user(99, user::name())));
    let reply = op.decode(&server::execute_with(&backend, &op.encode().unwrap()).await).unwrap();
    assert_eq!(reply.data, (Some(vec![1, 2]), None));
}

#[tokio::test]
async fn request_is_small() {
    let op = schema::query(query::user(1, (user::name(), user::posts(post::title()).first(5))));
    let bytes = op.encode().unwrap();
    // version, op, 1 field, field 1, 1 arg, arg 1, value 1,
    // 2 fields, field 2, field 5, 1 arg, arg 1, value 5, 1 field, field 2
    assert_eq!(bytes, [1, 0, 1, 1, 1, 1, 1, 2, 2, 5, 1, 1, 5, 1, 2]);
    assert_eq!(op.to_text().unwrap(), "query { user(id: 1) { name posts(first: 5) { title } } }");
}

#[tokio::test]
async fn response_has_no_field_tags() {
    let backend = Backend::sample();
    let op = schema::query(query::user(2, (user::id(), user::name())));
    let bytes = server::execute_with(&backend, &op.encode().unwrap()).await;
    // status ok, root bitmap (user present), id 2, "Linus", 0 errors
    assert_eq!(bytes, [0, 0, 2, 5, b'L', b'i', b'n', b'u', b's', 0]);
}

#[tokio::test]
async fn union_selection() {
    let backend = Backend::sample();
    let op = schema::query(query::search("rust", search_result::on(user::name(), post::title())));
    let reply = op.decode(&server::execute_with(&backend, &op.encode().unwrap()).await).unwrap();
    assert_eq!(
        reply.data,
        vec![
            search_result::Out::User("Rust Fan".to_string()),
            search_result::Out::Post("Why Rust".to_string()),
        ]
    );
}

#[tokio::test]
async fn unselected_union_variant_is_unknown() {
    let backend = Backend::sample();
    // Build the request by hand to leave the Post variant out entirely.
    let mut request = schema::query(query::search("rust", search_result::on(user::name(), ()))).request();
    let wireql::Sub::Union(variants) = &mut request.selection[0].sub else { panic!() };
    variants.retain(|(id, _)| *id == 1);
    let bytes = server::execute_with(&backend, &request.encode(schema::schema()).unwrap()).await;
    let response = wireql::Response::decode(schema::schema(), &request, &bytes).unwrap();
    let Some(wireql::Value::Object(root)) = response.data else { panic!() };
    let wireql::Value::List(hits) = &root[0] else { panic!() };
    assert!(matches!(hits[1], wireql::Value::Union(0, _)));
}

#[tokio::test]
async fn field_error_becomes_null_with_an_error() {
    let backend = Backend::sample();
    let op = schema::query(query::users((user::name(), user::email())));
    let reply = op.decode(&server::execute_with(&backend, &op.encode().unwrap()).await).unwrap();
    assert_eq!(reply.data[2], ("Rust Fan".to_string(), None));
    assert_eq!(reply.errors.len(), 1);
    assert_eq!(reply.errors[0].message, "email is private");
    // root field 0 (users), list item 2, field 1 (email)
    assert_eq!(reply.errors[0].path, [0, 2, 1]);
}

#[tokio::test]
async fn mutation_and_non_null_failure() {
    let backend = Backend::sample();
    let op = schema::mutation(mutation::create_post(NewPost::new(2, "Hello"), (post::id(), post::body(), post::author(user::name()))));
    let reply = op.decode(&server::execute_with(&backend, &op.encode().unwrap()).await).unwrap();
    assert_eq!(reply.data, (4, String::new(), "Linus".to_string()));

    // `createPost` is non-nullable, so a failure fails the whole request.
    let op = schema::mutation(mutation::create_post(NewPost::new(42, "Nope").body("text"), post::id()));
    let err = op.decode(&server::execute_with(&backend, &op.encode().unwrap()).await).unwrap_err();
    assert!(err.to_string().contains("no user with id 42"), "{err}");
}

#[tokio::test]
async fn map_into_own_struct() {
    #[derive(Debug, PartialEq)]
    struct Card {
        name: String,
        titles: Vec<String>,
    }
    let backend = Backend::sample();
    let card = (user::name(), user::posts(post::title())).map(|(name, titles)| Card { name, titles });
    let op = schema::query(query::user(2, card));
    let reply = op.decode(&server::execute_with(&backend, &op.encode().unwrap()).await).unwrap();
    assert_eq!(reply.data, Some(Card { name: "Linus".into(), titles: vec!["Kernel notes".into()] }));
}

#[tokio::test]
async fn server_rejects_bad_requests() {
    let backend = Backend::sample();
    let schema = schema::schema();
    let good = schema::query(query::user(1, user::name()));
    let bad: [&[u8]; 6] = [
        &[],                        // empty
        &[9, 0, 1, 2],              // wrong version
        &[1, 0, 1, 77],             // unknown field id
        &[1, 0, 1, 1, 0, 1, 2],     // missing required argument
        &[1, 0, 1, 1, 1, 1, 1, 0],  // empty selection on a struct
        &[1, 0, 200, 1],            // field count larger than the input
    ];
    for bytes in bad {
        assert!(Request::decode(schema, bytes).is_err(), "should reject {bytes:?}");
        // The server answers with a failure response instead of panicking.
        let response = server::execute_with(&backend, bytes).await;
        assert_eq!(response[0], 1);
        assert!(good.decode(&response).is_err());
    }
}

// ---------------------------------------------------------------- named structs

#[tokio::test]
async fn full_schema_struct() {
    use wireql::Select;
    let backend = Backend::sample();
    // `schema::User` holds every plain field of the schema struct.
    let op = schema::query(query::user(1, schema::User::select()));
    let reply = op.decode(&server::execute_with(&backend, &op.encode().unwrap()).await).unwrap();
    assert_eq!(
        reply.data,
        Some(schema::User { id: 1, name: "Ada".into(), email: Some("ada@example.com".into()), role: Role::Admin })
    );
    assert_eq!(op.to_text().unwrap(), "query { user(id: 1) { id name email role } }");
}

#[derive(Debug, PartialEq, wireql::Select)]
#[wireql(on = schema::Post)]
struct PostSummary {
    title: String,
    tags: Vec<String>,
    author: schema::User,
}

#[derive(Debug, PartialEq, wireql::Select)]
#[wireql(on = schema::User)]
struct Profile {
    name: String,
    email: Option<String>,
    #[wireql(field = posts, args(first = 1))]
    latest: Vec<PostSummary>,
    #[wireql(with = user::posts(post::id()))]
    post_ids: Vec<u64>,
}

#[derive(Debug, PartialEq, wireql::Select)]
#[wireql(on = schema::Query)]
struct Dashboard {
    users: Vec<schema::User>,
    #[wireql(with = query::user(2, Profile::select()))]
    me: Option<Profile>,
}

#[tokio::test]
async fn derived_structs() {
    use wireql::Select;
    let backend = Backend::sample();
    let op = schema::query(query::user(1, Profile::select()));
    assert_eq!(
        op.to_text().unwrap(),
        "query { user(id: 1) { name email posts(first: 1) { title tags author { id name email role } } posts { id } } }"
    );
    let reply = op.decode(&server::execute_with(&backend, &op.encode().unwrap()).await).unwrap();
    let profile = reply.data.unwrap();
    assert_eq!(profile.name, "Ada");
    assert_eq!(profile.post_ids, [1, 2]);
    assert_eq!(profile.latest.len(), 1);
    assert_eq!(profile.latest[0].title, "Binary formats");
    assert_eq!(profile.latest[0].author.name, "Ada");

    // A derived struct on the query root is a whole request.
    let op = schema::query(Dashboard::select());
    let reply = op.decode(&server::execute_with(&backend, &op.encode().unwrap()).await).unwrap();
    assert_eq!(reply.data.users.len(), 3);
    assert_eq!(reply.data.me.unwrap().name, "Linus");
    // user 3's email is private: null plus an error.
    assert_eq!(reply.data.users[2].email, None);
    assert_eq!(reply.errors.len(), 1);
}

// ---------------------------------------------------------------- async

#[tokio::test(flavor = "multi_thread")]
async fn execution_is_send_and_runs_on_other_threads() {
    use std::sync::Arc;
    let backend = Arc::new(Backend::sample());
    let op = schema::query(query::user(1, (user::name(), user::posts(post::title()))));
    let request = op.encode().unwrap();

    // `tokio::spawn` only accepts `Send` futures, so this is a compile-time
    // check as much as a runtime one.
    let tasks: Vec<_> = (0..8)
        .map(|_| {
            let (backend, request) = (backend.clone(), request.clone());
            tokio::spawn(async move { server::execute_with(&*backend, &request).await })
        })
        .collect();
    for task in tasks {
        let reply = op.decode(&task.await.unwrap()).unwrap();
        assert_eq!(reply.data.unwrap().0, "Ada");
    }
}

// ---------------------------------------------------------------- batching

#[tokio::test]
async fn nested_lookups_are_batched() {
    let backend = Backend::sample();
    // Three users, each asking for posts; three posts, each asking for its author.
    let op = schema::query(query::users((user::name(), user::posts((post::title(), post::author(user::name()))))));
    let reply = op.decode(&server::execute_with(&backend, &op.encode().unwrap()).await).unwrap();
    assert_eq!(reply.data[0].1[1], ("Why Rust".to_string(), "Ada".to_string()));
    assert_eq!(reply.data[1].1[0], ("Kernel notes".to_string(), "Linus".to_string()));
    assert!(reply.data[2].1.is_empty());
    // One lookup per level instead of one per row. Authors 1 and 2 are asked for once each.
    assert_eq!(backend.take_lookups(), [("posts_by_author", 3), ("user_by_id", 2)]);
}

#[tokio::test]
async fn long_lists_are_batched_too() {
    let backend = Backend::large(500);
    let op = schema::query(query::users((user::id(), user::posts((post::id(), post::author(user::id()))))));
    let reply = op.decode(&server::execute_with(&backend, &op.encode().unwrap()).await).unwrap();
    assert_eq!(reply.data.len(), 500);
    assert_eq!(reply.data[499], (500, vec![(999, 500), (1000, 500)]));
    assert_eq!(backend.take_lookups(), [("posts_by_author", 500), ("user_by_id", 500)]);
}

#[tokio::test]
async fn separate_branches_share_a_batch() {
    let backend = Backend::sample();
    // Two different root fields both need posts by author.
    let op = schema::query((query::user(1, user::posts(post::id())), query::user(2, user::posts(post::id()))));
    let reply = op.decode(&server::execute_with(&backend, &op.encode().unwrap()).await).unwrap();
    assert_eq!(reply.data, (Some(vec![1, 2]), Some(vec![3])));
    assert_eq!(backend.take_lookups(), [("posts_by_author", 2)]);
}

#[tokio::test]
async fn mutation_root_fields_run_in_order() {
    let backend = Backend::sample();
    let op = schema::mutation((
        mutation::create_post(NewPost::new(1, "first"), post::id()),
        mutation::create_post(NewPost::new(1, "second"), post::id()),
        mutation::create_post(NewPost::new(1, "third"), post::id()),
    ));
    let reply = op.decode(&server::execute_with(&backend, &op.encode().unwrap()).await).unwrap();
    assert_eq!(reply.data, (4, 5, 6));
}
