use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

use std::time::Duration;

use wireql_example::schema::{self, mutation, post, query, server, subscription, user, NewPost};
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

/// The example backend with subscriptions; the backend is returned to
/// watch what holds on to it.
fn live_app() -> (axum::Router, Arc<Backend>) {
    let backend = Arc::new(Backend::sample());
    let (queries, streams) = (backend.clone(), backend.clone());
    let endpoint = wireql_http::Endpoint::new(move |bytes: Vec<u8>| {
        let backend = queries.clone();
        async move { server::execute_with(&*backend, &bytes).await }
    })
    .subscriptions(move |bytes: Vec<u8>| server::subscribe_with(streams.clone(), &bytes));
    (endpoint.router(), backend)
}

async fn within<T>(what: impl std::future::Future<Output = T>) -> T {
    tokio::time::timeout(Duration::from_secs(5), what).await.expect("timed out")
}

#[tokio::test]
async fn subscription_events_arrive_over_a_websocket() {
    let (router, backend) = live_app();
    let client = Client::new(serve(router).await);
    let idle = Arc::strong_count(&backend);

    let op = schema::subscription(subscription::post_created((post::title(), post::author(user::name()))));
    let mut posts = client.subscribe(&op).await.unwrap();
    // Nothing yet: the socket is open and quiet.
    assert!(tokio::time::timeout(Duration::from_millis(100), posts.next()).await.is_err());

    // Mutations go over plain HTTP, as before, while the socket is open.
    for (author, title) in [(1, "One"), (2, "Two")] {
        let create = schema::mutation(mutation::create_post(NewPost::new(author, title), post::id()));
        client.send(&create).await.unwrap();
    }
    for expected in [("One", "Ada"), ("Two", "Linus")] {
        let reply = within(posts.next()).await.expect("the stream is open").unwrap();
        assert!(reply.errors.is_empty());
        assert_eq!(reply.data, (expected.0.to_string(), expected.1.to_string()));
    }

    // Closing the socket ends the subscription on the server: its stream,
    // and with it the stream's hold on the backend, goes away.
    assert!(Arc::strong_count(&backend) > idle);
    drop(posts);
    within(async {
        while Arc::strong_count(&backend) > idle {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await;
}

#[tokio::test]
async fn a_socket_answers_other_requests_once_and_closes() {
    let (router, _) = live_app();
    let client = Client::new(serve(router).await);

    let op = schema::query(query::user(1, user::name()));
    let mut answers = client.subscribe(&op).await.unwrap();
    assert_eq!(within(answers.next()).await.unwrap().unwrap().data, Some("Ada".to_string()));
    assert!(within(answers.next()).await.is_none());
    assert!(within(answers.next()).await.is_none());
}

#[tokio::test]
async fn subscriptions_are_websocket_only() {
    let (router, _) = live_app();
    let url = serve(router).await;
    let op = schema::subscription(subscription::post_created(post::id()));

    // By POST, a subscription gets one answer at once: a failure. No
    // response is ever held open.
    match within(Client::new(&url).send(&op)).await {
        Err(Error::Request(message)) => assert!(message.contains("a subscription is a stream of responses"), "{message}"),
        other => panic!("expected a refusal, got {other:?}"),
    }

    // An endpoint without subscriptions has no WebSocket route.
    let (plain, _) = app(None);
    match Client::new(serve(plain).await).subscribe(&op).await {
        Err(Error::Status(405)) => {}
        Err(other) => panic!("expected status 405, got {other}"),
        Ok(_) => panic!("expected status 405, got a socket"),
    }

    // Nobody there at all.
    assert!(matches!(Client::new("http://127.0.0.1:9/wireql").subscribe(&op).await, Err(Error::Connect(_))));
}
