---
satisfies: [R1, R2, R3]
---
# fn-5-http-transport.1 wireql-http crate: axum router and reqwest client

## Description
New crate with `server` and `client` features and an integration test that binds port 0.

**Size:** M
**Files:** `crates/wireql-http/Cargo.toml`, `crates/wireql-http/src/lib.rs`, `crates/wireql-http/tests/http.rs`, `Cargo.toml`
**Touches:** [crates/wireql-http/**, Cargo.toml]

### Approach
- The router takes a closure from bytes to a future of bytes, so it works with any generated `execute`.
- The integration test uses the schema-first example backend as a dev-dependency.

### Investigation targets
**Required** (read before coding):
- `crates/wireql-client/src/lib.rs` — `Operation::encode`/`decode` and `Reply`
- `crates/wireql-core/src/response.rs` — `Response::encode_failure`

## Acceptance
- [ ] Tests for R1, each status in R2 and each variant in R3
- [ ] `cargo test -p wireql-http` passes
- [ ] `cargo tree -p wireql-server` shows no axum, reqwest or tokio

## Done summary
wireql-http crate: router/router_with_limit (axum 0.8) and Client (reqwest 0.12, no TLS). Tests bind a local port: same reply as in-process, failed request = 200 + Error::Request, 405/415/413 without calling the handler, Connect/Status/Body variants. cargo tree shows no axum/reqwest/tokio in wireql, wireql-server, wireql-client.

stage: plan-sync - skipped(config: planSync.enabled != true)
## Evidence
- Commits:
- Tests: cargo test -p wireql-http
- PRs: