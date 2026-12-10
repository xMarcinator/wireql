use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

use wireql_example::schema::{self, post, query, server, user, NewPost};
use wireql_example::Backend;
use wireql_http::{Client, Error, CONTENT_TYPE};

/// Serve `app` on a free local port; returns the endpoint URL.
async fn serve(app: axum::Router) -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    format!("http://{addr}{}", wireql_http::PATH)
}

use wireql_http::axum;

/// The example backend behind a router. The counter says how often the handler ran.
fn app(limit: Option<usize>) -> (axum::Router, Arc<AtomicUsize>) {
    let backend = Arc::new(Backend::sample());
    let calls = Arc::new(AtomicUsize::new(0));
    let counter = calls.clone();
    let handler = move |bytes: Vec<u8>| {
        let (backend, counter) = (backend.clone(), counter.clone());
        async move {
            counter.fetch_add(1, Ordering::SeqCst);
            server::execute_with(&*backend, &bytes).await
        }
    };
    let router = match limit {
        Some(limit) => wireql_http::router_with_limit(handler, limit),
        None => wireql_http::router(handler),
    };
    (router, calls)
}

#[tokio::test]
async fn same_reply_as_in_process() {
    let (router, calls) = app(None);
    let client = Client::new(serve(router).await);

    let op = schema::query((query::user(1, (user::name(), user::posts(post::title()).first(1))), query::users(user::email())));
    let over_http = client.send(&op).await.unwrap();
    let in_process = op.decode(&server::execute_with(&Backend::sample(), &op.encode().unwrap()).await).unwrap();
    assert_eq!(over_http, in_process);
    assert_eq!(over_http.data.0, Some(("Ada".to_string(), vec!["Binary formats".to_string()])));
    // User 3's email is a field error: it travels in the reply.
    assert_eq!(over_http.errors.len(), 1);
    assert_eq!(calls.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn failed_request_is_a_reply_not_a_transport_error() {
    let (router, _) = app(None);
    let url = serve(router).await;

    // A non-nullable field fails: the whole request fails, with status 200.
    let op = schema::mutation(schema::mutation::create_post(NewPost::new(42, "Nope"), post::id()));
    match Client::new(&url).send(&op).await {
        Err(Error::Request(message)) => assert!(message.contains("no user with id 42"), "{message}"),
        other => panic!("expected Error::Request, got {other:?}"),
    }

    // Bytes that are no wireql request: still 200, failure in the body.
    let response = reqwest::Client::new().post(&url).header("content-type", CONTENT_TYPE).body(vec![9u8, 9, 9]).send().await.unwrap();
    assert_eq!(response.status(), 200);
    assert_eq!(response.headers()["content-type"], CONTENT_TYPE);
    let body = response.bytes().await.unwrap();
    assert_eq!(body[0], 1, "status byte 1 marks a failed response");
    assert!(String::from_utf8_lossy(&body).contains("invalid request"));
}

#[tokio::test]
async fn transport_problems_have_http_statuses() {
    let (router, calls) = app(Some(64));
    let url = serve(router).await;
    let http = reqwest::Client::new();
    let request = schema::query(query::users(user::name())).encode().unwrap();

    let get = http.get(&url).send().await.unwrap();
    assert_eq!(get.status(), 405);

    let json = http.post(&url).header("content-type", "application/json").body(request.clone()).send().await.unwrap();
    assert_eq!(json.status(), 415);
    let none = http.post(&url).body(request.clone()).send().await.unwrap();
    assert_eq!(none.status(), 415);

    let large = http.post(&url).header("content-type", CONTENT_TYPE).body(vec![0u8; 65]).send().await.unwrap();
    assert_eq!(large.status(), 413);
    assert_eq!(calls.load(Ordering::SeqCst), 0, "none of these may reach the handler");

    // At the limit, and with a parameter on the content type: accepted.
    let ok = http.post(&url).header("content-type", "Application/WireQL; charset=binary").body(request).send().await.unwrap();
    assert_eq!(ok.status(), 200);
    assert_eq!(calls.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn client_errors_are_distinct() {
    let op = schema::query(query::users(user::name()));

    // Nothing listens on this port.
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let dead = format!("http://{}/wireql", listener.local_addr().unwrap());
    drop(listener);
    assert!(matches!(Client::new(dead).send(&op).await, Err(Error::Connect(_))));

    // The server exists but the path does not.
    let (router, _) = app(None);
    let url = serve(router).await;
    let wrong_path = url.replace("/wireql", "/elsewhere");
    assert!(matches!(Client::new(wrong_path).send(&op).await, Err(Error::Status(404))));

    // A 200 whose body is not a wireql response.
    let junk = axum::Router::new().route("/wireql", axum::routing::post(|| async { "hello" }));
    let url = serve(junk).await;
    assert!(matches!(Client::new(url).send(&op).await, Err(Error::Body(_))));
}
