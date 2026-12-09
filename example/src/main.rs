//! Run with `cargo run -p wireql-example`.

use wireql::FieldSet;
use wireql_example::schema::{self, post, query, search_result, server, user, Role};
use wireql_example::Backend;

/// Your own type for a decoded selection, filled with `.map(..)`.
struct UserCard {
    name: String,
    role: Role,
    post_titles: Vec<String>,
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect::<Vec<_>>().join(" ")
}

fn main() -> Result<(), wireql::Error> {
    let backend = Backend::sample();

    // Build a request. Every name below is a generated function, so the
    // editor completes it and the compiler checks it. No strings.
    let op = schema::query((
        query::user(
            1,
            (user::name(), user::role(), user::posts(post::title()).first(2))
                .map(|(name, role, post_titles)| UserCard { name, role, post_titles }),
        ),
        query::search("rust", search_result::on(user::name(), (post::title(), post::tags()))),
    ));

    let request = op.encode()?;
    println!("request as text : {}", op.to_text()?);
    println!("request on wire : {} bytes: {}", request.len(), hex(&request));

    // The server only ever sees bytes.
    let response = server::execute(&backend, &request);
    println!("response on wire: {} bytes: {}", response.len(), hex(&response));

    // The decoded type follows from the selection:
    // (Option<UserCard>, Vec<search_result::Out<String, (String, Vec<String>)>>)
    let reply = op.decode(&response)?;
    let (card, hits) = reply.data;
    if let Some(card) = card {
        println!("\nuser: {} ({:?}), posts: {:?}", card.name, card.role, card.post_titles);
    }
    for hit in hits {
        match hit {
            search_result::Out::User(name) => println!("hit: user {name}"),
            search_result::Out::Post((title, tags)) => println!("hit: post {title:?} tagged {tags:?}"),
            search_result::Out::Unknown => println!("hit: something newer than this client"),
        }
    }
    Ok(())
}
