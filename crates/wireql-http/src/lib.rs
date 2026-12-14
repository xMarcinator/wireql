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
//! long-running HTTP response. One socket is all a client needs: it
//! carries any number of subscriptions, queries and mutations at the same
//! time, each under an id the client picks.
//!
//! ```ignore
//! let app = wireql_http::Endpoint::new(handler)
//!     .socket(move |bytes| schema::server::subscribe_with(backend.clone(), &bytes))
//!     .router();
//!
//! let socket = client.connect().await?;
//! let mut posts = socket.subscribe(&schema::subscription(subscription::post_created(post::title())))?;
//! let reply = socket.send(&schema::query(query::user(1, user::name()))).await?;
//! while let Some(event) = posts.next().await { .. }
//! ```
//!
//! # Socket messages
//!
//! Every WebSocket message is binary: `kind:u8  id:u32 (big-endian)  payload`.
//!
//! | From | Kind | Payload | Meaning |
//! |---|---|---|---|
//! | client | 0 start | a wireql request | run it under this id |
//! | client | 1 stop | none | end the operation with this id |
//! | server | 0 next | a wireql response | one answer: the reply to a query or mutation, or one event |
//! | server | 1 complete | none | no more answers for this id; it can be used again |
//!
//! A query or mutation gets one `next` and a `complete`. A subscription
//! gets a `next` per event, and a `complete` if its events end. After
//! `stop` the server sends nothing more for the id, not even `complete`.
//! Operations run independently: answers arrive as they are ready, in any
//! order across ids. A message the server cannot read, or a `start` with
//! an id that is running, closes the socket with code 1008.
//!
//! HTTP status codes describe the transport only. A request that reaches the
//! handler is answered with 200, also when wireql rejects it: that failure
//! is encoded in the body, where every wireql client already looks for it.

/// The route the router serves.
pub const PATH: &str = "/wireql";

/// The content type of requests and responses.
pub const CONTENT_TYPE: &str = "application/wireql";

/// How many operations one socket may have running at once. A `start`
/// beyond it closes the socket.
pub const MAX_SOCKET_OPERATIONS: usize = 1024;

#[cfg(any(feature = "server", feature = "client"))]
mod frame {
    /// Client to server: run the request in the payload under this id.
    pub const START: u8 = 0;
    /// Client to server: end the operation with this id.
    pub const STOP: u8 = 1;
    /// Server to client: one response for this id.
    pub const NEXT: u8 = 0;
    /// Server to client: no more responses for this id.
    pub const COMPLETE: u8 = 1;

    pub fn write(kind: u8, id: u32, payload: &[u8]) -> Vec<u8> {
        let mut out = Vec::with_capacity(5 + payload.len());
        out.push(kind);
        out.extend_from_slice(&id.to_be_bytes());
        out.extend_from_slice(payload);
        out
    }

    pub fn read(message: &[u8]) -> Option<(u8, u32, &[u8])> {
        let (kind, rest) = message.split_first()?;
        let (id, payload) = rest.split_first_chunk::<4>()?;
        Some((*kind, u32::from_be_bytes(*id), payload))
    }
}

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
    use std::collections::HashMap;

    use axum::extract::ws::{CloseFrame, Message, WebSocket, WebSocketUpgrade};
    use futures_util::future::{select, Either};
    use futures_util::stream::{self, AbortHandle, Abortable, SelectAll, Stream, StreamExt};
    use futures_util::SinkExt;
    use axum::extract::rejection::BytesRejection;
    use axum::extract::DefaultBodyLimit;
    use axum::http::{header, HeaderMap, StatusCode};
    use axum::response::IntoResponse;
    use axum::routing::post;
    use axum::Router;

    use super::{frame, CONTENT_TYPE, DEFAULT_BODY_LIMIT, MAX_SOCKET_OPERATIONS, PATH};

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

        /// Serve a WebSocket on `GET /wireql`: the one connection a client
        /// needs for subscriptions, and for queries and mutations too if it
        /// likes. `run` turns a request into its stream of responses, as
        /// the generated `server::subscribe_with` does: many for a
        /// subscription, one for anything else.
        ///
        /// A socket runs any number of operations at once (up to
        /// [`MAX_SOCKET_OPERATIONS`]); see the crate documentation for the
        /// messages. An operation's stream is dropped when the client stops
        /// it or the socket closes.
        ///
        /// Without this there is no WebSocket route. A subscription sent
        /// by POST always goes to the handler and gets its one answer: a
        /// failure.
        pub fn socket<F, S>(mut self, run: F) -> Self
        where
            F: Fn(Vec<u8>) -> S + Send + Sync + 'static,
            S: Stream<Item = Vec<u8>> + Send + 'static,
        {
            self.subscriptions = Some(Arc::new(move |body| Box::pin(run(body))));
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

    /// A router with `POST /wireql`, answering with whatever `handler`
    /// returns for the request body. Merge it into a larger axum app or
    /// serve it as it is. [`Endpoint`] has the options.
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
        Endpoint::new(handler).router()
    }

    /// Like [`router`], accepting request bodies up to `max_body` bytes.
    pub fn router_with_limit<F, Fut>(handler: F, max_body: usize) -> Router
    where
        F: Fn(Vec<u8>) -> Fut + Clone + Send + Sync + 'static,
        Fut: Future<Output = Vec<u8>> + Send + 'static,
    {
        Endpoint::new(handler).body_limit(max_body).router()
    }

    /// What a running operation yields: `(id, generation, response)`, and
    /// at its end `(id, generation, None)`.
    type Answers = Pin<Box<dyn Stream<Item = (u32, u64, Option<Vec<u8>>)> + Send>>;

    /// One socket, many operations.
    async fn serve_socket(socket: WebSocket, run: Subscriber) {
        let (mut sender, mut receiver) = socket.split();
        let mut running: SelectAll<Answers> = SelectAll::new();
        // Which operation holds each id. The generation tells a finished
        // operation from a newer one that took over its id.
        let mut ids: HashMap<u32, (u64, AbortHandle)> = HashMap::new();
        let mut generation = 0u64;

        let refuse = |reason: &'static str| Message::Close(Some(CloseFrame { code: 1008, reason: reason.into() }));
        loop {
            let incoming = if running.is_empty() {
                Either::Right(receiver.next().await)
            } else {
                match select(running.next(), receiver.next()).await {
                    Either::Left((answer, _)) => Either::Left(answer),
                    Either::Right((message, _)) => Either::Right(message),
                }
            };
            let reply = match incoming {
                Either::Left(Some((id, of, answer))) => {
                    // Stopped, or the id is in other hands: say nothing.
                    if ids.get(&id).is_none_or(|(current, _)| *current != of) {
                        continue;
                    }
                    match answer {
                        Some(response) => frame::write(frame::NEXT, id, &response),
                        None => {
                            ids.remove(&id);
                            frame::write(frame::COMPLETE, id, &[])
                        }
                    }
                }
                Either::Left(None) => continue,
                Either::Right(Some(Ok(Message::Binary(message)))) => {
                    match frame::read(&message) {
                        Some((frame::START, id, request)) => {
                            if ids.contains_key(&id) {
                                let _ = sender.send(refuse("an operation with this id is running")).await;
                                return;
                            }
                            if ids.len() >= MAX_SOCKET_OPERATIONS {
                                let _ = sender.send(refuse("too many operations on one socket")).await;
                                return;
                            }
                            generation += 1;
                            let of = generation;
                            let (handle, registration) = AbortHandle::new_pair();
                            let answers = Abortable::new(run(request.to_vec()), registration)
                                .map(move |response| (id, of, Some(response)))
                                .chain(stream::once(async move { (id, of, None) }));
                            running.push(Box::pin(answers));
                            ids.insert(id, (of, handle));
                        }
                        Some((frame::STOP, id, _)) => {
                            // Aborting drops the operation's stream. An id
                            // that is not running is fine: it may just have
                            // completed.
                            if let Some((_, handle)) = ids.remove(&id) {
                                handle.abort();
                            }
                        }
                        _ => {
                            let _ = sender.send(refuse("not a wireql socket message")).await;
                            return;
                        }
                    }
                    continue;
                }
                // Pings are answered by axum.
                Either::Right(Some(Ok(Message::Ping(_) | Message::Pong(_)))) => continue,
                Either::Right(Some(Ok(Message::Text(_)))) => {
                    let _ = sender.send(refuse("wireql socket messages are binary")).await;
                    return;
                }
                // Closed or broken: dropping `running` ends every operation.
                Either::Right(_) => return,
            };
            if sender.send(Message::Binary(reply.into())).await.is_err() {
                return;
            }
        }
    }
}

#[cfg(feature = "server")]
pub use server::{router, router_with_limit, Endpoint};

#[cfg(feature = "client")]
mod client {
    use std::fmt;

    use wireql_client::{FieldSet, Operation, Reply};

    use std::collections::HashMap;
    use std::sync::atomic::{AtomicU32, Ordering};
    use std::sync::Arc;

    use futures_util::{SinkExt, StreamExt};
    use tokio::sync::mpsc;
    use tokio_tungstenite::tungstenite::{self, Message};

    use super::{frame, CONTENT_TYPE};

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
        /// Open the WebSocket to the same address (`http://` becomes
        /// `ws://`). One [`Socket`] serves any number of operations.
        pub async fn connect(&self) -> Result<Socket, Error> {
            let url = match self.url.split_once("://") {
                Some(("http", rest)) => format!("ws://{rest}"),
                Some(("https", rest)) => format!("wss://{rest}"),
                _ => self.url.clone(),
            };
            let (stream, _) = tokio_tungstenite::connect_async(url).await.map_err(|e| match e {
                // The server answered, but not with an upgrade: for example
                // 405 from an endpoint without a socket.
                tungstenite::Error::Http(response) => Error::Status(response.status().as_u16()),
                other => Error::Connect(other.to_string()),
            })?;
            let (commands, inbox) = mpsc::unbounded_channel();
            tokio::spawn(run_socket(stream, inbox));
            Ok(Socket { commands, next_id: Arc::new(AtomicU32::new(1)) })
        }

        /// Start one subscription on a socket of its own. For more than
        /// one, [`Client::connect`] once and use the [`Socket`].
        pub async fn subscribe<'a, On, S: FieldSet<On>>(
            &self,
            op: &'a Operation<On, S>,
        ) -> Result<Subscription<'a, On, S>, Error> {
            self.connect().await?.subscribe(op)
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

    type WebSocket = tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;
    /// What an operation receives: responses, or why there will be none.
    type Answers = mpsc::UnboundedSender<Result<Vec<u8>, String>>;

    enum Command {
        Start { id: u32, request: Vec<u8>, answers: Answers },
        Stop { id: u32 },
    }

    /// One WebSocket to the server, for any number of operations at once:
    /// subscriptions, and queries and mutations too. From
    /// [`Client::connect`].
    ///
    /// Cloning is cheap; clones share the connection. It closes when the
    /// socket, its clones and every subscription started on it are dropped.
    #[derive(Clone)]
    pub struct Socket {
        commands: mpsc::UnboundedSender<Command>,
        next_id: Arc<AtomicU32>,
    }

    impl Socket {
        /// Start a subscription. Read the events with
        /// [`Subscription::next`]; dropping it stops the subscription on
        /// the server and leaves the socket open.
        ///
        /// Returns as soon as the request is on its way. A failure to
        /// start is the first thing `next` yields.
        pub fn subscribe<'a, On, S: FieldSet<On>>(&self, op: &'a Operation<On, S>) -> Result<Subscription<'a, On, S>, Error> {
            let request = op.encode().map_err(Error::Encode)?;
            let id = self.next_id.fetch_add(1, Ordering::Relaxed);
            let (answers, inbox) = mpsc::unbounded_channel();
            self.commands
                .send(Command::Start { id, request, answers })
                .map_err(|_| Error::Connect("the socket is closed".into()))?;
            Ok(Subscription { op, id, inbox, commands: self.commands.clone() })
        }

        /// Send a query or mutation over the socket and wait for its
        /// reply. Other operations on the socket carry on meanwhile.
        pub async fn send<On, S: FieldSet<On>>(&self, op: &Operation<On, S>) -> Result<Reply<S::Out>, Error> {
            match self.subscribe(op)?.next().await {
                Some(reply) => reply,
                None => Err(Error::Connect("the server completed the operation without an answer".into())),
            }
        }
    }

    /// The task behind a [`Socket`]: sends what the handles ask for and
    /// hands each answer to the operation it belongs to.
    async fn run_socket(mut stream: WebSocket, mut commands: mpsc::UnboundedReceiver<Command>) {
        let mut open: HashMap<u32, Answers> = HashMap::new();
        let failure = loop {
            tokio::select! {
                command = commands.recv() => {
                    let message = match command {
                        Some(Command::Start { id, request, answers }) => {
                            open.insert(id, answers);
                            frame::write(frame::START, id, &request)
                        }
                        // Nothing to stop once the server has completed it.
                        Some(Command::Stop { id }) => match open.remove(&id) {
                            Some(_) => frame::write(frame::STOP, id, &[]),
                            None => continue,
                        },
                        // Every handle is gone.
                        None => {
                            let _ = stream.close(None).await;
                            return;
                        }
                    };
                    if let Err(e) = stream.send(Message::Binary(message.into())).await {
                        break e.to_string();
                    }
                }
                message = stream.next() => match message {
                    Some(Ok(Message::Binary(message))) => match frame::read(&message) {
                        Some((frame::NEXT, id, response)) => {
                            if let Some(answers) = open.get(&id) {
                                let _ = answers.send(Ok(response.to_vec()));
                            }
                        }
                        // Dropping the sender ends the operation's inbox.
                        Some((frame::COMPLETE, id, _)) => {
                            open.remove(&id);
                        }
                        _ => break "the server sent a message this client does not understand".to_string(),
                    },
                    Some(Ok(Message::Close(Some(close)))) if !close.reason.is_empty() => {
                        break format!("the server closed the socket: {}", close.reason)
                    }
                    Some(Ok(Message::Close(_))) | None => break "the server closed the socket".to_string(),
                    // Pings are answered by the stream itself.
                    Some(Ok(_)) => {}
                    Some(Err(e)) => break e.to_string(),
                },
            }
        };
        // Tell everything still waiting, then let go: later calls on the
        // handles find the socket closed.
        for answers in open.into_values() {
            let _ = answers.send(Err(failure.clone()));
        }
    }

    /// A running subscription, from [`Socket::subscribe`] or
    /// [`Client::subscribe`]. Dropping it stops it on the server.
    pub struct Subscription<'a, On, S> {
        op: &'a Operation<On, S>,
        id: u32,
        inbox: mpsc::UnboundedReceiver<Result<Vec<u8>, String>>,
        commands: mpsc::UnboundedSender<Command>,
    }

    impl<On, S: FieldSet<On>> Subscription<'_, On, S> {
        /// Wait for the next event. `None` when the server has completed
        /// the subscription.
        ///
        /// `Err(Error::Request)` is a failure the server reported: one
        /// event that failed, after which more can arrive, or a
        /// subscription that could not start, after which it completes.
        /// `Err(Error::Connect)` means the socket broke; it is the last
        /// item.
        pub async fn next(&mut self) -> Option<Result<Reply<S::Out>, Error>> {
            Some(match self.inbox.recv().await? {
                Ok(response) => decode(self.op, &response),
                Err(reason) => Err(Error::Connect(reason)),
            })
        }
    }

    impl<On, S> Drop for Subscription<'_, On, S> {
        fn drop(&mut self) {
            let _ = self.commands.send(Command::Stop { id: self.id });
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
pub use client::{Client, Error, Socket, Subscription};
