# HTTP transport

## Goal & Context

Requests and responses are byte vectors passed between functions in one process. This spec adds a
real transport so a client and a server run as separate processes.

## API Contracts

```
POST /wireql
Content-Type: application/wireql
<request bytes>

200  application/wireql   <response bytes>      (also for wireql-level failures: they are encoded in the body)
405  other methods        413  body over the limit        415  other content types
```

```rust
// feature "server" (axum)
let app: axum::Router = wireql_http::router(move |bytes| { let b = backend.clone(); async move { server::execute(&b, &bytes).await } });

// feature "client" (reqwest)
let client = wireql_http::Client::new("http://127.0.0.1:4000/wireql");
let reply = client.send(&query(..)).await?;      // Result<Reply<T>, wireql_http::Error>
```

- `Error` distinguishes: connection failure, non-200 status (with the status), undecodable body.
- Default body limit 1 MiB, settable on the router.

## Acceptance Criteria

- **R1:** A request sent with `Client::send` to a `router` on a local port returns the same `Reply` as the in-process call. Errors: malformed request bytes give 200 with the encoded failure response and `send` returns it as a failed reply, not a transport error.
- **R2:** The server rejects wrong method (405), wrong content type (415) and oversized body (413) without calling the handler. No other error surface.
- **R3:** The client maps unreachable server, non-200 status and undecodable body to distinct `Error` variants. No other error surface.
- **R4:** The example runs as two processes: a `server` binary and a `client` binary that prints the same output as today's single-process demo. Errors: client started without a server prints the connection error and exits non-zero.

## Early proof point

Task fn-5-http-transport.1 validates the handler signature against both generated entry points (`execute` and `execute_with`). If it does not fit, re-evaluate before writing the example binaries.

## Boundaries

- No TLS, authentication, compression, keep-alive tuning or streaming.
- No transports other than HTTP.
- `wireql-server` and `wireql-client` stay free of HTTP and runtime dependencies.

## Quick commands

```bash
cargo test -p wireql-http
```
