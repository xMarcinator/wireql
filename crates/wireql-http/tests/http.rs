use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

use std::time::Duration;

use futures_util::StreamExt as _;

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

/// The example backend with a socket; the backend is returned to watch
/// what holds on to it.
fn live_app() -> (axum::Router, Arc<Backend>) {
    let backend = Arc::new(Backend::sample());
    let (queries, streams) = (backend.clone(), backend.clone());
    let endpoint = wireql_http::Endpoint::new(move |bytes: Vec<u8>| {
        let backend = queries.clone();
        async move { server::execute_with(&*backend, &bytes).await }
    })
    .socket(move |bytes: Vec<u8>| server::subscribe_with(streams.clone(), &bytes));
    (endpoint.router(), backend)
}

async fn within<T>(what: impl std::future::Future<Output = T>) -> T {
    tokio::time::timeout(Duration::from_secs(5), what).await.expect("timed out")
}

/// Wait until nothing but the app itself holds the backend.
async fn released(backend: &Arc<Backend>, idle: usize) {
    within(async {
        while Arc::strong_count(backend) > idle {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await;
}

fn new_post(author: u64, title: &str) -> wireql::Operation<schema::Mutation, impl wireql::FieldSet<schema::Mutation, Out = u64>> {
    schema::mutation(mutation::create_post(NewPost::new(author, title), post::id()))
}

#[tokio::test]
async fn one_socket_carries_everything() {
    let (router, backend) = live_app();
    let idle = Arc::strong_count(&backend);
    let socket = Client::new(serve(router).await).connect().await.unwrap();

    // Two subscriptions with different arguments and selections.
    let all = schema::subscription(subscription::post_created((post::title(), post::author(user::name()))));
    let by_linus = schema::subscription(subscription::post_created(post::title()).author_id(Some(2)));
    let mut everything = socket.subscribe(&all).unwrap();
    let mut linus = socket.subscribe(&by_linus).unwrap();

    // A query on the same socket. Its reply also shows the server has read
    // the two subscriptions before it, so no event can be missed below.
    let ada = socket.send(&schema::query(query::user(1, user::name()))).await.unwrap();
    assert_eq!(ada.data, Some("Ada".to_string()));
    tokio::time::sleep(Duration::from_millis(50)).await;

    // Mutations on the same socket, while both subscriptions are open.
    assert_eq!(within(socket.send(&new_post(1, "One"))).await.unwrap().data, 4);
    assert_eq!(within(socket.send(&new_post(2, "Two"))).await.unwrap().data, 5);

    for expected in [("One", "Ada"), ("Two", "Linus")] {
        let reply = within(everything.next()).await.expect("open").unwrap();
        assert_eq!(reply.data, (expected.0.to_string(), expected.1.to_string()));
    }
    // Each subscription gets its own events, decoded with its own selection.
    assert_eq!(within(linus.next()).await.expect("open").unwrap().data, "Two");

    // Stopping one leaves the other, and the socket, running.
    drop(everything);
    within(socket.send(&new_post(2, "Three"))).await.unwrap();
    assert_eq!(within(linus.next()).await.expect("open").unwrap().data, "Three");
    assert!(Arc::strong_count(&backend) > idle);

    // A failed request is an answer for its own id; nothing else notices.
    match within(socket.send(&new_post(42, "Nobody"))).await {
        Err(Error::Request(message)) => assert!(message.contains("no user with id 42"), "{message}"),
        other => panic!("expected a refusal, got {other:?}"),
    }
    within(socket.send(&new_post(2, "Four"))).await.unwrap();
    assert_eq!(within(linus.next()).await.expect("open").unwrap().data, "Four");

    // With the last handle gone the socket closes and the server lets go.
    drop(linus);
    drop(socket);
    released(&backend, idle).await;
}

#[tokio::test]
async fn stopping_a_subscription_ends_it_on_the_server() {
    let (router, backend) = live_app();
    let idle = Arc::strong_count(&backend);
    let socket = Client::new(serve(router).await).connect().await.unwrap();

    let op = schema::subscription(subscription::post_created(post::id()));
    let subscription = socket.subscribe(&op).unwrap();
    socket.send(&schema::query(query::user(1, user::name()))).await.unwrap();
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert!(Arc::strong_count(&backend) > idle);

    // The socket stays open: only the one operation's stream is dropped.
    drop(subscription);
    released(&backend, idle).await;
    assert_eq!(socket.send(&schema::query(query::user(2, user::name()))).await.unwrap().data, Some("Linus".to_string()));
}

#[tokio::test]
async fn many_requests_at_once_get_their_own_answers() {
    let (router, _) = live_app();
    let socket = Client::new(serve(router).await).connect().await.unwrap();

    let ops: Vec<_> = (1..=3u64).cycle().take(60).map(|id| (id, schema::query(query::user(id, user::id())))).collect();
    let replies = within(futures_util::future::join_all(ops.iter().map(|(_, op)| socket.send(op)))).await;
    for ((id, _), reply) in ops.iter().zip(replies) {
        assert_eq!(reply.unwrap().data, Some(*id));
    }
}

#[tokio::test]
async fn a_subscription_on_a_socket_of_its_own() {
    let (router, backend) = live_app();
    let idle = Arc::strong_count(&backend);
    let client = Client::new(serve(router).await);

    let op = schema::subscription(subscription::post_created(post::title()));
    let mut posts = client.subscribe(&op).await.unwrap();
    assert!(tokio::time::timeout(Duration::from_millis(100), posts.next()).await.is_err());
    // The mutation goes by POST while the socket is open.
    client.send(&new_post(1, "By post")).await.unwrap();
    assert_eq!(within(posts.next()).await.expect("open").unwrap().data, "By post");

    // The subscription was the socket's only handle.
    drop(posts);
    released(&backend, idle).await;
}

#[tokio::test]
async fn a_subscription_that_ends_is_completed() {
    // A server whose every operation yields two answers and ends.
    let backend = Arc::new(Backend::sample());
    let endpoint = wireql_http::Endpoint::new(|_| async { Vec::new() }).socket(move |bytes: Vec<u8>| {
        let backend = backend.clone();
        futures_util::stream::iter(0..2).then(move |_| {
            let (backend, bytes) = (backend.clone(), bytes.clone());
            // The answer to a query for user 1's id: something that decodes.
            async move { server::execute_with(&*backend, &bytes).await }
        })
    });
    let socket = Client::new(serve(endpoint.router()).await).connect().await.unwrap();

    let query = schema::query(query::user(1, user::id()));
    let mut answers = socket.subscribe(&query).unwrap();
    assert_eq!(within(answers.next()).await.unwrap().unwrap().data, Some(1));
    assert_eq!(within(answers.next()).await.unwrap().unwrap().data, Some(1));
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

    // An endpoint without a socket has no WebSocket route.
    let (plain, _) = app(None);
    match Client::new(serve(plain).await).connect().await {
        Err(Error::Status(405)) => {}
        Err(other) => panic!("expected status 405, got {other}"),
        Ok(_) => panic!("expected status 405, got a socket"),
    }

    // Nobody there at all.
    assert!(matches!(Client::new("http://127.0.0.1:9/wireql").connect().await, Err(Error::Connect(_))));
}

/// The socket protocol, spoken by hand.
mod raw {
    use futures_util::{SinkExt, StreamExt};
    use tokio_tungstenite::tungstenite::Message;

    use super::*;

    type Raw = tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

    async fn connect() -> Raw {
        let (router, _) = live_app();
        let url = serve(router).await.replace("http://", "ws://");
        tokio_tungstenite::connect_async(url).await.unwrap().0
    }

    fn message(kind: u8, id: u32, payload: &[u8]) -> Message {
        let mut bytes = vec![kind];
        bytes.extend_from_slice(&id.to_be_bytes());
        bytes.extend_from_slice(payload);
        Message::Binary(bytes.into())
    }

    /// The close reason the server gives after `sent`.
    async fn refusal(sent: Vec<Message>) -> String {
        let mut socket = connect().await;
        for message in sent {
            socket.send(message).await.unwrap();
        }
        loop {
            match within(socket.next()).await {
                Some(Ok(Message::Close(Some(close)))) => {
                    assert_eq!(u16::from(close.code), 1008);
                    return close.reason.to_string();
                }
                Some(Ok(_)) => continue,
                other => panic!("expected a close with a reason, got {other:?}"),
            }
        }
    }

    #[tokio::test]
    async fn messages_are_kind_id_payload() {
        let mut socket = connect().await;
        let op = schema::query(query::user(2, user::name()));
        socket.send(message(0, 7, &op.encode().unwrap())).await.unwrap();

        // next: kind 0, the id, the response.
        let Some(Ok(Message::Binary(next))) = within(socket.next()).await else { panic!("expected a message") };
        assert_eq!(next[..5], [0, 0, 0, 0, 7]);
        assert_eq!(op.decode(&next[5..]).unwrap().data, Some("Linus".to_string()));
        // complete: kind 1, the id, nothing else.
        let Some(Ok(Message::Binary(complete))) = within(socket.next()).await else { panic!("expected a message") };
        assert_eq!(complete[..], [1, 0, 0, 0, 7]);

        // The id is free again; stopping something that is not running is fine.
        socket.send(message(1, 99, &[])).await.unwrap();
        socket.send(message(0, 7, &op.encode().unwrap())).await.unwrap();
        let Some(Ok(Message::Binary(next))) = within(socket.next()).await else { panic!("expected a message") };
        assert_eq!(next[..5], [0, 0, 0, 0, 7]);
    }

    #[tokio::test]
    async fn an_invalid_request_is_an_answer_not_a_broken_socket() {
        let mut socket = connect().await;
        socket.send(message(0, 1, &[9, 9, 9])).await.unwrap();
        let Some(Ok(Message::Binary(next))) = within(socket.next()).await else { panic!("expected a message") };
        // Status byte 1: a failure response, under the id that asked.
        assert_eq!(next[..6], [0, 0, 0, 0, 1, 1]);
        let Some(Ok(Message::Binary(complete))) = within(socket.next()).await else { panic!("expected a message") };
        assert_eq!(complete[..], [1, 0, 0, 0, 1]);
    }

    #[tokio::test]
    async fn after_stop_the_server_is_silent_about_the_id() {
        let mut socket = connect().await;
        let watch = schema::subscription(subscription::post_created(post::id())).encode().unwrap();
        let probe = schema::query(query::user(1, user::id())).encode().unwrap();
        socket.send(message(0, 1, &watch)).await.unwrap();
        socket.send(message(1, 1, &[])).await.unwrap();
        // The next thing heard is about the probe: no `complete` for id 1.
        socket.send(message(0, 2, &probe)).await.unwrap();
        let Some(Ok(Message::Binary(next))) = within(socket.next()).await else { panic!("expected a message") };
        assert_eq!(next[..5], [0, 0, 0, 0, 2]);
    }

    #[tokio::test]
    async fn protocol_violations_close_the_socket_with_a_reason() {
        let watch = schema::subscription(subscription::post_created(post::id())).encode().unwrap();
        assert_eq!(refusal(vec![message(0, 1, &watch), message(0, 1, &watch)]).await, "an operation with this id is running");
        assert_eq!(refusal(vec![message(5, 1, &[])]).await, "not a wireql socket message");
        assert_eq!(refusal(vec![Message::Binary(vec![0, 1].into())]).await, "not a wireql socket message");
        assert_eq!(refusal(vec![Message::Text("query { users { id } }".into())]).await, "wireql socket messages are binary");
    }
}
