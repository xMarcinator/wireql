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

    use axum::body::Bytes;
    use axum::extract::rejection::BytesRejection;
    use axum::extract::DefaultBodyLimit;
    use axum::http::{header, HeaderMap, StatusCode};
    use axum::response::IntoResponse;
    use axum::routing::post;
    use axum::Router;

    use super::{CONTENT_TYPE, DEFAULT_BODY_LIMIT, PATH};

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
        let route = post(move |headers: HeaderMap, body: Result<Bytes, BytesRejection>| {
            let handler = handler.clone();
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
                    Ok(body) => body,
                    Err(rejection) => return rejection.into_response(),
                };
                let response = handler(body.to_vec()).await;
                ([(header::CONTENT_TYPE, CONTENT_TYPE)], response).into_response()
            }
        });
        Router::new().route(PATH, route).layer(DefaultBodyLimit::max(max_body))
    }
}

#[cfg(feature = "server")]
pub use server::{router, router_with_limit};

#[cfg(feature = "client")]
mod client {
    use std::fmt;

    use wireql_client::{FieldSet, Operation, Reply};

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
            match op.decode(&body) {
                Ok(reply) => Ok(reply),
                // Status byte 1: a well-formed "the request failed" response.
                Err(e) if body.first() == Some(&1) => Err(Error::Request(e.to_string())),
                Err(e) => Err(Error::Body(e)),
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
pub use client::{Client, Error};
