//! Run with `cargo run -p wireql-example`.

use wireql::Select;
use wireql_example::schema::{self, post, query, search_result, server, user, Role};
use wireql_example::Backend;

/// Your own view of a user. The derive ties every field to the schema
/// struct, checks its type at compile time and decodes straight into it.
#[derive(Debug, Select)]
#[allow(dead_code)] // only printed through Debug
#[wireql(on = schema::User)]
struct UserCard {
    name: String,
    role: Role,
    #[wireql(field = posts, args(first = 2))]
    recent_posts: Vec<PostTitle>,
}

#[derive(Debug, Select)]
#[allow(dead_code)] // only printed through Debug
#[wireql(on = schema::Post)]
struct PostTitle {
    title: String,
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect::<Vec<_>>().join(" ")
}

#[tokio::main]
async fn main() -> Result<(), wireql::Error> {
    let backend = Backend::sample();

    // Build a request. Every name below is a generated function, so the
    // editor completes it and the compiler checks it. No strings.
    let op = schema::query((
        // A derived struct: no tuples, no mapping.
        query::user(1, UserCard::select()),
        // The generated schema struct: every plain field of `User`.
        query::user(2, schema::User::select()),
        // Hand-picked fields, decoded as a tuple.
        query::search("rust", search_result::on(user::name(), (post::title(), post::tags()))),
    ));

    let request = op.encode()?;
    println!("request as text : {}", op.to_text()?);
    println!("request on wire : {} bytes: {}", request.len(), hex(&request));

    // The server only ever sees bytes.
    let response = server::execute_with(&backend, &request).await;
    println!("response on wire: {} bytes: {}", response.len(), hex(&response));

    // The decoded type follows from the selection:
    // (Option<UserCard>, Option<schema::User>, Vec<search_result::Out<..>>)
    let reply = op.decode(&response)?;
    let (card, full, hits) = reply.data;
    println!("\ncard: {card:?}");
    println!("full: {full:?}");
    for hit in hits {
        match hit {
            search_result::Out::User(name) => println!("hit: user {name}"),
            search_result::Out::Post((title, tags)) => println!("hit: post {title:?} tagged {tags:?}"),
            search_result::Out::Unknown => println!("hit: something newer than this client"),
        }
    }

    // The same kind of request, written as text: handy for tools and tests.
    // Parsing checks it against the schema and gives the same bytes.
    let text = r#"query { user(id: 1) { name email posts(first: 1) { title } } }"#;
    let parsed = wireql::Request::parse(schema::schema(), text)?;
    let response = server::execute_with(&backend, &parsed.encode(schema::schema())?).await;
    let response = wireql::Response::decode(schema::schema(), &parsed, &response)?;
    println!("\ntext request    : {text}");
    println!("text response   : {}", response.to_text(schema::schema(), &parsed)?);

    // Batching: the posts of every user, and the author of every post, are
    // one lookup each instead of one per row.
    backend.take_lookups();
    let op = schema::query(query::users((user::name(), user::posts((post::title(), post::author(user::name()))))));
    let response = server::execute_with(&backend, &op.encode()?).await;
    op.decode(&response)?;
    println!("\nnested query    : {}", op.to_text()?);
    println!("batched lookups : {:?}", backend.take_lookups());
    Ok(())
}
