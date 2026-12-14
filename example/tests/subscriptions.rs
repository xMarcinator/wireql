use std::sync::Arc;
use std::time::Duration;

use futures_util::StreamExt;
use wireql_example::schema::{self, mutation, post, query, server, subscription, user, NewPost};
use wireql_example::Backend;

async fn create(backend: &Backend, author: u64, title: &str) {
    let op = schema::mutation(mutation::create_post(NewPost::new(author, title), post::id()));
    op.decode(&server::execute_with(backend, &op.encode().unwrap()).await).unwrap();
}

#[tokio::test]
async fn each_event_is_a_response_to_the_request() {
    let backend = Arc::new(Backend::sample());
    // The author is a nested field: it is resolved for every event.
    let op = schema::subscription(subscription::post_created((post::title(), post::author(user::name()))));
    assert_eq!(op.to_text().unwrap(), "subscription { postCreated { title author { name } } }");
    let mut events = server::subscribe_with(backend.clone(), &op.encode().unwrap());

    // Nothing has happened yet: the stream is open and waiting. The first
    // poll is also what starts the subscription.
    assert!(tokio::time::timeout(Duration::from_millis(20), events.next()).await.is_err());

    create(&backend, 1, "First").await;
    create(&backend, 2, "Second").await;
    for expected in [("First", "Ada"), ("Second", "Linus")] {
        let reply = op.decode(&events.next().await.unwrap()).unwrap();
        assert!(reply.errors.is_empty());
        assert_eq!(reply.data, (expected.0.to_string(), expected.1.to_string()));
    }
}

#[tokio::test]
async fn arguments_reach_the_resolver() {
    let backend = Arc::new(Backend::sample());
    let op = schema::subscription(subscription::post_created(post::title()).author_id(Some(2)));
    let mut events = server::subscribe_with(backend.clone(), &op.encode().unwrap());
    assert!(tokio::time::timeout(Duration::from_millis(20), events.next()).await.is_err());

    create(&backend, 1, "By Ada").await;
    create(&backend, 2, "By Linus").await;
    assert_eq!(op.decode(&events.next().await.unwrap()).unwrap().data, "By Linus");
}

#[tokio::test]
async fn the_stream_ends_with_its_source() {
    let backend = Arc::new(Backend::sample());
    let op = schema::subscription(subscription::post_created(post::id()));
    let mut events = server::subscribe_with(backend.clone(), &op.encode().unwrap());
    assert!(tokio::time::timeout(Duration::from_millis(20), events.next()).await.is_err());
    create(&backend, 1, "Last").await;
    assert_eq!(op.decode(&events.next().await.unwrap()).unwrap().data, 4);

    // The stream holds the backend alive; dropping it lets go.
    assert_eq!(Arc::strong_count(&backend), 2);
    drop(events);
    assert_eq!(Arc::strong_count(&backend), 1);
}

#[tokio::test]
async fn other_requests_get_one_response_from_subscribe() {
    let backend = Arc::new(Backend::sample());
    let op = schema::query(query::user(1, user::name()));
    let all: Vec<Vec<u8>> = server::subscribe_with(backend.clone(), &op.encode().unwrap()).collect().await;
    assert_eq!(all.len(), 1);
    assert_eq!(op.decode(&all[0]).unwrap().data, Some("Ada".to_string()));

    // An invalid request: one failure response.
    let all: Vec<Vec<u8>> = server::subscribe_with(backend, &[9, 9]).collect().await;
    assert_eq!(all.len(), 1);
    assert!(op.decode(&all[0]).unwrap_err().to_string().contains("invalid request"));
}

#[tokio::test]
async fn execute_refuses_a_subscription() {
    let backend = Backend::sample();
    let op = schema::subscription(subscription::post_created(post::id()));
    let error = op.decode(&server::execute_with(&backend, &op.encode().unwrap()).await).unwrap_err();
    assert!(error.to_string().contains("a subscription is a stream of responses"), "{error}");
}
