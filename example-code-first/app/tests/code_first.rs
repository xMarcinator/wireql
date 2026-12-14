use blog_api::{mutation, post, query, search_result, server, user, NewPost, Role, User};
use blog_app::Backend;
use wireql::Select;

#[derive(Debug, PartialEq, Select)]
#[wireql(on = blog_api::User)]
struct Profile {
    name: String,
    role: Role,
    #[wireql(field = posts, args(first = 1))]
    latest: Vec<blog_api::Post>,
}

#[tokio::test]
async fn round_trip_through_the_api_package() {
    let backend = Backend::sample();
    let op = blog_api::query((query::user(1, Profile::select()), query::users(User::select())));
    let reply = op.decode(&server::execute(&backend, &op.encode().unwrap()).await).unwrap();
    let (profile, users) = reply.data;
    let profile = profile.unwrap();
    assert_eq!(profile.name, "Ada");
    assert_eq!(profile.role, Role::Admin);
    assert_eq!(profile.latest.len(), 1);
    assert_eq!(profile.latest[0].title, "Binary formats");
    assert_eq!(users[1], User { id: 2, name: "Linus".into(), email: None, role: Role::Member });
}

#[tokio::test]
async fn union_default_argument_and_mutation() {
    let backend = Backend::sample();
    let op = blog_api::query(query::search("why", search_result::on((), post::title())));
    let reply = op.decode(&server::execute(&backend, &op.encode().unwrap()).await).unwrap();
    assert_eq!(reply.data, vec![search_result::Out::Post("Why Rust".to_string())]);

    // `body` falls back to its `#[default("")]`.
    let new = NewPost::new(1, "New");
    let op = blog_api::mutation(mutation::create_post(new, (post::id(), post::body(), post::tags(), post::author(user::name()))));
    let reply = op.decode(&server::execute(&backend, &op.encode().unwrap()).await).unwrap();
    assert_eq!(reply.data, (4, String::new(), Vec::new(), "Ada".to_string()));

    // Optional fields are set by name; a list travels inside the input.
    let new = NewPost::new(2, "Tagged").body("text").tags(vec!["a".to_string(), "b".to_string()]);
    let op = blog_api::mutation(mutation::create_post(new, (post::body(), post::tags())));
    assert_eq!(op.to_text().unwrap(), r#"mutation { create_post(post: {author_id: 2, title: "Tagged", body: "text", tags: ["a", "b"]}) { body tags } }"#);
    let reply = op.decode(&server::execute(&backend, &op.encode().unwrap()).await).unwrap();
    assert_eq!(reply.data, ("text".to_string(), vec!["a".to_string(), "b".to_string()]));

    // A client built before `body` and `tags` existed sends neither: the
    // server fills in the default.
    let mut request = op.request();
    let wireql::Value::Input(fields) = &mut request.selection[0].args[0].1 else { panic!("an input") };
    fields.truncate(2);
    let response = server::execute(&backend, &request.encode(blog_api::schema()).unwrap()).await;
    assert_eq!(op.decode(&response).unwrap().data, (String::new(), Vec::new()));
}

#[tokio::test]
async fn rust_definition_produces_the_expected_schema() {
    let schema = blog_api::schema();
    assert_eq!(schema.structs.len(), 5); // User, Post, Query, Mutation, Subscription
    assert!(schema.query.is_some() && schema.mutation.is_some());
    assert!(blog_api::SCHEMA_SOURCE.contains("5: posts(1: first u32 = 10) [Post]"));
    assert!(blog_api::SCHEMA_SOURCE.contains("input NewPost {\n  1: author_id u64\n  2: title string\n  3: body string = \"\"\n  4: tags [string]?\n}"));
    assert!(blog_api::SCHEMA_SOURCE.contains("1: create_post(1: post NewPost) Post"));
    // Same ids as the wire format: user(id: 1) { name }
    let op = blog_api::query(query::user(1, user::name()));
    assert_eq!(op.encode().unwrap(), [1, 0, 1, 1, 1, 1, 1, 1, 2]);
}

#[tokio::test]
async fn nested_lookups_are_batched() {
    let backend = Backend::sample();
    let op = blog_api::query(query::users(user::posts(post::author(user::name()))));
    let reply = op.decode(&server::execute(&backend, &op.encode().unwrap()).await).unwrap();
    assert_eq!(reply.data, vec![vec!["Ada".to_string(), "Ada".to_string()], vec!["Linus".to_string()]]);
    // One call for the posts of both users, one for the two distinct authors
    // of three posts: not 2 + 3 single lookups.
    assert_eq!(backend.take_lookups(), [("posts_by_author", 2), ("user_by_id", 2)]);
}

#[tokio::test]
async fn a_subscription_declared_in_rust_streams_until_it_ends() {
    use futures_util::StreamExt;

    let backend = std::sync::Arc::new(Backend::sample());
    let op = blog_api::subscription(blog_api::subscription::countdown(2));
    assert_eq!(op.to_text().unwrap(), "subscription { countdown(from: 2) }");
    let events: Vec<Vec<u8>> = server::subscribe(backend, &op.encode().unwrap()).collect().await;
    let values: Vec<u32> = events.iter().map(|event| op.decode(event).unwrap().data).collect();
    assert_eq!(values, [2, 1, 0]);
}
