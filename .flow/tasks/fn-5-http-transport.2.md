---
satisfies: [R4]
---
# fn-5-http-transport.2 Run the example as a server and a client process

## Description
Two binaries sharing the demo queries of `main.rs`, plus README instructions.

**Size:** S
**Files:** `example/src/bin/server.rs`, `example/src/bin/client.rs`, `example/Cargo.toml`, `README.md`
**Touches:** [example/src/bin/**, example/Cargo.toml, README.md]

### Approach
- Keep `main.rs` as the in-process demo.
- Port from an environment variable with a fixed default.

### Investigation targets
**Required** (read before coding):
- `example/src/main.rs`

## Acceptance
- [ ] Server started in one terminal, client in another prints the demo output
- [ ] Client without a server exits non-zero with the connection error
- [ ] README transport section added and 'Not done yet' updated

## Done summary
example gains --bin server and --bin client; ran as two processes on port 4317: client printed card/full/hits/field error/mutation/refusal, exit 0; without a server it printed the connection error and exited 1. Deviation from R4: the client prints its own demo, not byte-for-byte the in-process demo's output (that demo prints wire bytes and batch counts, which a remote client cannot see).

stage: plan-sync - skipped(config: planSync.enabled != true)
## Evidence
- Commits:
- Tests: cargo run -p wireql-example --bin server / --bin client
- PRs: