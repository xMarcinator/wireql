//! A client for `--bin server`. Run with `cargo run -p wireql-example --bin client`.
//!
//! Talks to http://127.0.0.1:4000/wireql, or to `$WIREQL_URL`. It shares
//! only the generated `schema` module with the server.

use std::process::ExitCode;

use wireql::Select;
use wireql_example::schema::{self, mutation, post, query, search_result, subscription, user, NewPost, Role};
use wireql_http::Client;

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

async fn run(client: &Client) -> Result<(), wireql_http::Error> {
    let op = schema::query((
        query::user(1, UserCard::select()),
        query::user(2, schema::User::select()),
        query::search("rust", search_result::on(user::name(), (post::title(), post::tags()))),
    ));
    let (card, full, hits) = client.send(&op).await?.data;
    println!("card: {card:?}");
    println!("full: {full:?}");
    for hit in hits {
        match hit {
            search_result::Out::User(name) => println!("hit: user {name}"),
            search_result::Out::Post((title, tags)) => println!("hit: post {title:?} tagged {tags:?}"),
            search_result::Out::Unknown => println!("hit: something newer than this client"),
        }
    }

    // A field error comes back next to the data: user 3 keeps the email private.
    let reply = client.send(&schema::query(query::users((user::name(), user::email())))).await?;
    println!("\nusers: {:?}", reply.data);
    for error in &reply.errors {
        println!("field error at {:?}: {}", error.path, error.message);
    }

    // A subscription: a WebSocket that delivers one reply per event.
    let watch = schema::subscription(subscription::post_created((post::title(), post::author(user::name()))));
    let mut created = client.subscribe(&watch).await?;
    // There is no message saying "subscribed": give the server a moment to
    // start listening before causing the event.
    tokio::time::sleep(std::time::Duration::from_millis(100)).await;

    let new = NewPost::new(2, "Sent over HTTP").tags(vec!["http".to_string()]);
    let (id, author) = client.send(&schema::mutation(mutation::create_post(new, (post::id(), post::author(user::name()))))).await?.data;
    println!("\ncreated post {id} by {author}");
    if let Some(event) = created.next().await {
        let (title, author) = event?.data;
        println!("subscription saw: {title:?} by {author}");
    }
    drop(created); // closes the socket, which ends the subscription

    // A request the server refuses is an error of its own kind, not a broken connection.
    let nobody = NewPost::new(42, "No such author");
    match client.send(&schema::mutation(mutation::create_post(nobody, post::id()))).await {
        Err(wireql_http::Error::Request(message)) => println!("refused: {message}"),
        other => println!("unexpected: {other:?}"),
    }
    Ok(())
}

#[tokio::main]
async fn main() -> ExitCode {
    let url = std::env::var("WIREQL_URL").unwrap_or_else(|_| "http://127.0.0.1:4000/wireql".to_string());
    match run(&Client::new(&url)).await {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("{url}: {error}");
            ExitCode::FAILURE
        }
    }
}
