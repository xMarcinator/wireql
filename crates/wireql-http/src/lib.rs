//! HTTP transport for wireql.
//!
//! A request is the body of `POST /wireql` with content type
//! `application/wireql`; the response body is the wireql response.
//!
//! ```ignore
//! // Server (feature `server`): any function from request bytes to response bytes.
//! let backend = Arc::new(Backend::new());
//! let app = wireql_http::router(move |bytes| {
//!     let backend = backend.clone();
//!     async move { schema::server::execute_with(&*backend, &bytes).await }
//! });
//! axum::serve(listener, app).await?;
//!
//! // Client (feature `client`).
//! let client = wireql_http::Client::new("http://127.0.0.1:4000/wireql");
//! let reply = client.send(&schema::query(query::user(1, user::name()))).await?;
//! ```
//!
//! Subscriptions go over a WebSocket on the same path, never over a
//! long-running HTTP response. One socket carries one subscription: the
//! client sends the request as a binary message, the server sends one
//! binary message per event, each a wireql response. Either side ends it
//! by closing the socket.
//!
//! ```ignore
//! let app = wireql_http::Endpoint::new(handler)
//!     .subscriptions(move |bytes| schema::server::subscribe_with(backend.clone(), &bytes))
//!     .router();
//!
//! let mut posts = client.subscribe(&schema::subscription(subscription::post_created(post::title()))).await?;
//! while let Some(event) = posts.next().await { .. }
//! ```
//!
//! HTTP status codes describe the transport only. A request that reaches the
//! handler is answered with 200, also when wireql rejects it: that failure
//! is encoded in the body, where every wireql client already looks for it.

/// The route the router serves.
pub const PATH: &str = "/wireql";

/// The content type of requests and responses.
pub const CONTENT_TYPE: &str = "application/wireql";

/// The largest request body accepted by [`router`]: 1 MiB.
pub const DEFAULT_BODY_LIMIT: usize = 1024 * 1024;

#[cfg(feature = "server")]
pub use axum;

#[cfg(feature = "server")]
mod server {
    use std::future::Future;
    use std::pin::Pin;
    use std::sync::Arc;

    use axum::body::Bytes;
    use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
    use futures_util::future::{select, Either};
    use futures_util::stream::{Stream, StreamExt};
    use futures_util::SinkExt;
    use axum::extract::rejection::BytesRejection;
    use axum::extract::DefaultBodyLimit;
    use axum::http::{header, HeaderMap, StatusCode};
    use axum::response::IntoResponse;
    use axum::routing::post;
    use axum::Router;

    use super::{CONTENT_TYPE, DEFAULT_BODY_LIMIT, PATH};

    type Handler = Arc<dyn Fn(Vec<u8>) -> Pin<Box<dyn Future<Output = Vec<u8>> + Send>> + Send + Sync>;
    type Subscriber = Arc<dyn Fn(Vec<u8>) -> Pin<Box<dyn Stream<Item = Vec<u8>> + Send>> + Send + Sync>;

    /// The wireql endpoint, with its options. [`router`] is the short form
    /// for one without subscriptions.
    #[derive(Clone)]
    pub struct Endpoint {
        handler: Handler,
        subscriptions: Option<Subscriber>,
        max_body: usize,
    }

    impl Endpoint {
        /// An endpoint answering with whatever `handler` returns for the
        /// request body.
        pub fn new<F, Fut>(handler: F) -> Self
        where
            F: Fn(Vec<u8>) -> Fut + Send + Sync + 'static,
            Fut: Future<Output = Vec<u8>> + Send + 'static,
        {
            Endpoint { handler: Arc::new(move |body| Box::pin(handler(body))), subscriptions: None, max_body: DEFAULT_BODY_LIMIT }
        }

        /// Serve subscriptions over WebSocket: `GET /wireql` upgrades, the
        /// client's first binary message is the request, and `subscribe`
        /// turns it into the stream of responses, sent one per message.
        /// The stream is dropped when the client closes the socket; the
        /// socket is closed when the stream ends.
        ///
        /// Without this there is no WebSocket route. A subscription sent
        /// by POST always goes to the handler and gets its one answer: a
        /// failure.
        pub fn subscriptions<F, S>(mut self, subscribe: F) -> Self
        where
            F: Fn(Vec<u8>) -> S + Send + Sync + 'static,
            S: Stream<Item = Vec<u8>> + Send + 'static,
        {
            self.subscriptions = Some(Arc::new(move |body| Box::pin(subscribe(body))));
            self
        }

        /// Accept request bodies up to `max_body` bytes. The default is
        /// [`DEFAULT_BODY_LIMIT`].
        pub fn body_limit(mut self, max_body: usize) -> Self {
            self.max_body = max_body;
            self
        }

        /// A router with `POST /wireql`. Merge it into a larger axum app or
        /// serve it as it is.
        pub fn router(self) -> Router {
            let max_body = self.max_body;
            let subscriptions = self.subscriptions.clone();
            let route = post(move |headers: HeaderMap, body: Result<Bytes, BytesRejection>| {
                let endpoint = self.clone();
                async move {
                    // Parameters such as `; charset=..` are ignored.
                    let wireql = headers
                        .get(header::CONTENT_TYPE)
                        .and_then(|value| value.to_str().ok())
                        .and_then(|value| value.split(';').next())
                        .is_some_and(|value| value.trim().eq_ignore_ascii_case(CONTENT_TYPE));
                    if !wireql {
                        return StatusCode::UNSUPPORTED_MEDIA_TYPE.into_response();
                    }
                    let body = match body {
                        Ok(body) => body.to_vec(),
                        Err(rejection) => return rejection.into_response(),
                    };
                    let response = (endpoint.handler)(body).await;
                    ([(header::CONTENT_TYPE, CONTENT_TYPE)], response).into_response()
                }
            });
            let route = match subscriptions {
                Some(subscribe) => route.get(move |upgrade: WebSocketUpgrade| async move {
                    upgrade.max_message_size(max_body).on_upgrade(move |socket| serve_socket(socket, subscribe))
                }),
                None => route,
            };
            Router::new().route(PATH, route).layer(DefaultBodyLimit::max(max_body))
        }
    }

    /// One subscription on one socket.
    async fn serve_socket(socket: WebSocket, subscribe: Subscriber) {
        let (mut sender, mut receiver) = socket.split();
        // The request is the first binary message. Pings are answered by axum.
        let request = loop {
            match receiver.next().await {
                Some(Ok(Message::Binary(request))) => break request.to_vec(),
                Some(Ok(Message::Ping(_) | Message::Pong(_))) => continue,
                // Text, a close, or a broken connection: nothing to serve.
                _ => return,
            }
        };
        let mut events = subscribe(request);
        loop {
            match select(events.next(), receiver.next()).await {
                Either::Left((Some(event), _)) => {
                    if sender.send(Message::Binary(event.into())).await.is_err() {
                        return;
                    }
                }
                // The events are over: say goodbye.
                Either::Left((None, _)) => {
                    let _ = sender.send(Message::Close(None)).await;
                    return;
                }
                Either::Right((Some(Ok(Message::Ping(_) | Message::Pong(_))), _)) => {}
                // The client closed, vanished, or sent something else: stop.
                // Dropping `events` ends the subscription.
                Either::Right(_) => return,
            }
        }
    }

    /// A router with `POST /wireql`, answering with whatever `handler`
    /// returns for the request body. Merge it into a larger axum app or
    /// serve it as it is.
    ///
    /// | Status | When |
    /// |---|---|
    /// | 200 | the handler ran; wireql-level failures are in the body |
    /// | 405 | the method is not POST |
    /// | 413 | the body is larger than the limit |
    /// | 415 | the content type is not `application/wireql` |
    pub fn router<F, Fut>(handler: F) -> Router
    where
        F: Fn(Vec<u8>) -> Fut + Clone + Send + Sync + 'static,
        Fut: Future<Output = Vec<u8>> + Send + 'static,
    {
        router_with_limit(handler, DEFAULT_BODY_LIMIT)
    }

    /// Like [`router`], accepting request bodies up to `max_body` bytes.
    pub fn router_with_limit<F, Fut>(handler: F, max_body: usize) -> Router
    where
        F: Fn(Vec<u8>) -> Fut + Clone + Send + Sync + 'static,
        Fut: Future<Output = Vec<u8>> + Send + 'static,
    {
        Endpoint::new(handler).body_limit(max_body).router()
    }
}

#[cfg(feature = "server")]
pub use server::{router, router_with_limit, Endpoint};

#[cfg(feature = "client")]
mod client {
    use std::fmt;

    use wireql_client::{FieldSet, Operation, Reply};

    use futures_util::{SinkExt, StreamExt};
    use tokio_tungstenite::tungstenite::{self, Message};

    use super::CONTENT_TYPE;

    /// Why [`Client::send`] produced no reply.
    #[derive(Debug)]
    pub enum Error {
        /// The operation is not valid for the schema; nothing was sent.
        Encode(wireql_core::Error),
        /// The server could not be reached, or the connection broke.
        Connect(String),
        /// The server answered with this HTTP status instead of 200.
        Status(u16),
        /// The response body is not a wireql response to this operation.
        Body(wireql_core::Error),
        /// The server ran the request and it failed as a whole: the request
        /// was invalid, or a non-nullable field failed with no nullable
        /// parent. The message is the server's.
        Request(String),
    }

    impl fmt::Display for Error {
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            match self {
                Error::Encode(e) => write!(f, "cannot encode the request: {e}"),
                Error::Connect(e) => write!(f, "cannot reach the server: {e}"),
                Error::Status(code) => write!(f, "the server answered with HTTP status {code}"),
                Error::Body(e) => write!(f, "cannot decode the response: {e}"),
                Error::Request(e) => write!(f, "{e}"),
            }
        }
    }

    impl std::error::Error for Error {}

    /// Sends operations to one wireql endpoint. Cloning is cheap and clones
    /// share their connections.
    #[derive(Debug, Clone)]
    pub struct Client {
        http: reqwest::Client,
        url: String,
    }

    impl Client {
        /// `url` is the full endpoint, for example `http://127.0.0.1:4000/wireql`.
        pub fn new(url: impl Into<String>) -> Self {
            Client { http: reqwest::Client::new(), url: url.into() }
        }

        /// Send an operation and decode its reply.
        pub async fn send<On, S: FieldSet<On>>(&self, op: &Operation<On, S>) -> Result<Reply<S::Out>, Error> {
            let request = op.encode().map_err(Error::Encode)?;
            let response = self
                .http
                .post(&self.url)
                .header(reqwest::header::CONTENT_TYPE, CONTENT_TYPE)
                .body(request)
                .send()
                .await
                .map_err(|e| Error::Connect(describe(&e)))?;
            if response.status() != reqwest::StatusCode::OK {
                return Err(Error::Status(response.status().as_u16()));
            }
            let body = response.bytes().await.map_err(|e| Error::Connect(describe(&e)))?;
            decode(op, &body)
        }
    }

    impl Client {
        /// Start a subscription, over a WebSocket to the same address
        /// (`http://` becomes `ws://`). Read the events with
        /// [`Subscription::next`]. Dropping the subscription closes the
        /// socket, which ends it on the server.
        pub async fn subscribe<'a, On, S: FieldSet<On>>(
            &self,
            op: &'a Operation<On, S>,
        ) -> Result<Subscription<'a, On, S>, Error> {
            let request = op.encode().map_err(Error::Encode)?;
            let url = match self.url.split_once("://") {
                Some(("http", rest)) => format!("ws://{rest}"),
                Some(("https", rest)) => format!("wss://{rest}"),
                _ => self.url.clone(),
            };
            let (mut socket, _) = tokio_tungstenite::connect_async(url).await.map_err(|e| match e {
                // The server answered, but not with an upgrade: for example
                // 405 from an endpoint without subscriptions.
                tungstenite::Error::Http(response) => Error::Status(response.status().as_u16()),
                other => Error::Connect(other.to_string()),
            })?;
            socket.send(Message::Binary(request.into())).await.map_err(|e| Error::Connect(e.to_string()))?;
            Ok(Subscription { op, socket })
        }
    }

    fn decode<On, S: FieldSet<On>>(op: &Operation<On, S>, body: &[u8]) -> Result<Reply<S::Out>, Error> {
        match op.decode(body) {
            Ok(reply) => Ok(reply),
            // Status byte 1: a well-formed "the request failed" response.
            Err(e) if body.first() == Some(&1) => Err(Error::Request(e.to_string())),
            Err(e) => Err(Error::Body(e)),
        }
    }

    /// A running subscription, from [`Client::subscribe`].
    pub struct Subscription<'a, On, S> {
        op: &'a Operation<On, S>,
        socket: tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>,
    }

    impl<On, S: FieldSet<On>> Subscription<'_, On, S> {
        /// Wait for the next event. `None` when the server has ended the
        /// stream.
        ///
        /// `Err(Error::Request)` is a failure the server reported: one
        /// event that failed, after which more can arrive, or a
        /// subscription that could not start, after which the stream ends.
        /// After `Error::Connect` the connection is broken.
        pub async fn next(&mut self) -> Option<Result<Reply<S::Out>, Error>> {
            loop {
                match self.socket.next().await? {
                    Ok(Message::Binary(event)) => return Some(decode(self.op, &event)),
                    Ok(Message::Close(_)) => return None,
                    // Pings are answered by the socket itself.
                    Ok(_) => continue,
                    Err(tungstenite::Error::ConnectionClosed | tungstenite::Error::AlreadyClosed) => return None,
                    Err(e) => return Some(Err(Error::Connect(e.to_string()))),
                }
            }
        }
    }

    /// The error with its causes: reqwest's own message stops at "error sending request".
    fn describe(error: &reqwest::Error) -> String {
        let mut text = error.to_string();
        let mut source = std::error::Error::source(error);
        while let Some(cause) = source {
            text.push_str(": ");
            text.push_str(&cause.to_string());
            source = cause.source();
        }
        text
    }
}

#[cfg(feature = "client")]
pub use client::{Client, Error, Subscription};
