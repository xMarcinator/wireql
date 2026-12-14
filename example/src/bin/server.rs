//! The blog API over HTTP. Run with `cargo run -p wireql-example --bin server`,
//! then `cargo run -p wireql-example --bin client` in another terminal.
//!
//! Listens on 127.0.0.1:4000, or on `$WIREQL_ADDR`.

use std::sync::Arc;

use wireql_example::schema::server;
use wireql_example::Backend;
use wireql_http::axum;

#[tokio::main]
async fn main() -> std::io::Result<()> {
    let addr = std::env::var("WIREQL_ADDR").unwrap_or_else(|_| "127.0.0.1:4000".to_string());
    let backend = Arc::new(Backend::sample());

    // The transport hands over the request body and sends back what it
    // gets: one response by POST, a stream of them over a WebSocket.
    let (queries, streams) = (backend.clone(), backend);
    let app = wireql_http::Endpoint::new(move |request: Vec<u8>| {
        let backend = queries.clone();
        async move { server::execute_with(&*backend, &request).await }
    })
    .subscriptions(move |request: Vec<u8>| server::subscribe_with(streams.clone(), &request))
    .router();

    let listener = tokio::net::TcpListener::bind(&addr).await?;
    println!("wireql server on http://{}{}", listener.local_addr()?, wireql_http::PATH);
    axum::serve(listener, app).await
}
