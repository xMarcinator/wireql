use blog_api::{mutation, post, query, search_result, server, user, Role, User};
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
    let op = blog_api::mutation(mutation::create_post(1, "New", (post::id(), post::body(), post::author(user::name()))));
    let reply = op.decode(&server::execute(&backend, &op.encode().unwrap()).await).unwrap();
    assert_eq!(reply.data, (4, String::new(), "Ada".to_string()));
}

#[tokio::test]
async fn rust_definition_produces_the_expected_schema() {
    let schema = blog_api::schema();
    assert_eq!(schema.structs.len(), 4); // User, Post, Query, Mutation
    assert!(schema.query.is_some() && schema.mutation.is_some());
    assert!(blog_api::SCHEMA_SOURCE.contains("5: posts(1: first u32 = 10) [Post]"));
    assert!(blog_api::SCHEMA_SOURCE.contains("1: create_post(1: author_id u64, 2: title string, 3: body string = \"\") Post"));
    // Same ids as the wire format: user(id: 1) { name }
    let op = blog_api::query(query::user(1, user::name()));
    assert_eq!(op.encode().unwrap(), [1, 0, 1, 1, 1, 1, 1, 1, 2]);
}
