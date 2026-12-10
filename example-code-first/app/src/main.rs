//! Run with `cargo run -p blog-app`.
//!
//! Everything typed here comes from the `blog-api` package, whose schema is
//! written in Rust.

use blog_api::{mutation, post, query, search_result, server, user, NewPost, User};
use blog_app::Backend;
use wireql::Select;

/// A view of a user, checked against `blog_api::User` at compile time.
#[derive(Select)]
#[wireql(on = blog_api::User)]
struct Profile {
    name: String,
    email: Option<String>,
    #[wireql(field = posts, args(first = 2))]
    recent: Vec<PostLine>,
}

#[derive(Select)]
#[wireql(on = blog_api::Post)]
struct PostLine {
    title: String,
    tags: Vec<String>,
}

#[tokio::main]
async fn main() -> Result<(), wireql::Error> {
    let backend = Backend::sample();

    // 1. A derived struct.
    let op = blog_api::query(query::user(1, Profile::select()));
    let request = op.encode()?;
    let response = server::execute(&backend, &request).await;
    println!("{}", op.to_text()?);
    println!("  request {} bytes, response {} bytes", request.len(), response.len());
    if let Some(profile) = op.decode(&response)?.data {
        println!("  {} <{}>", profile.name, profile.email.as_deref().unwrap_or("no email"));
        for line in profile.recent {
            println!("    - {} {:?}", line.title, line.tags);
        }
    }

    // 2. The whole struct, as defined in the API package.
    let op = blog_api::query(query::users(User::select()));
    let response = server::execute(&backend, &op.encode()?).await;
    println!("\n{}", op.to_text()?);
    for u in op.decode(&response)?.data {
        println!("  {u:?}");
    }

    // 3. Hand-picked fields and a union.
    let op = blog_api::query(query::search("rust", search_result::on(user::name(), post::title())));
    let response = server::execute(&backend, &op.encode()?).await;
    println!("\n{}", op.to_text()?);
    for hit in op.decode(&response)?.data {
        match hit {
            search_result::Out::User(name) => println!("  user {name}"),
            search_result::Out::Post(title) => println!("  post {title}"),
            search_result::Out::Unknown => println!("  something newer than this client"),
        }
    }

    // 4. A mutation.
    let op = blog_api::mutation(mutation::create_post(NewPost::new(2, "Hello").body("First!"), (post::id(), post::author(user::name()))));
    let response = server::execute(&backend, &op.encode()?).await;
    let (id, author) = op.decode(&response)?.data;
    println!("\n{}", op.to_text()?);
    println!("  created post {id} by {author}");

    // The schema itself, exported from the Rust definition.
    println!("\n--- blog_api::SCHEMA_SOURCE ---\n{}", blog_api::SCHEMA_SOURCE);
    Ok(())
}
