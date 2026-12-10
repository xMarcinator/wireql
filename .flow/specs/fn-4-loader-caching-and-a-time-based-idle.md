# Loader caching and a time-based idle window

## Goal & Context

`Loader` batches keys but has two gaps. It never caches, so the same key asked for at two depths of
one request is fetched twice. And it decides "no new keys are arriving" by yielding once, so a
resolver that awaits other I/O before calling `load` misses the batch and falls back to the 10 ms
`max_wait`. The code-first example also still does unbatched lookups.

## API Contracts

```rust
Loader::new(batch_fn)
    .cached()                         // remember results for the life of this loader
    .idle(Duration::from_millis(1))   // send when no key arrived for this long

loader.prime(key, value);             // put a known value into the cache
loader.clear(&key);  loader.clear_all();
```

- Without `.cached()` and `.idle()` behaviour is exactly as today.
- A cached loader is meant to be built per request; the README says so.
- With `.idle(d)` a batch is sent at the first of: `max_batch` keys, no new key for `d`, `max_wait` since the first key.

## Acceptance Criteria

- **R1:** With `.cached()`, a key loaded twice, in the same or a later batch, reaches the batch function once. `prime` prevents a fetch; `clear` and `clear_all` force the next one. Errors: a failed batch caches nothing, so the next `load` retries; a key the batch function did not return is cached as missing.
- **R2:** With `.idle(d)`, keys from tasks that each await up to less than `d` before loading land in one batch. Errors and boundaries: `max_batch` still splits; `max_wait` still bounds the delay when keys keep arriving; `idle(Duration::ZERO)` behaves like the default.
- **R3:** Dropping every waiting `load` future before the batch runs leaves the loader usable, and a later `load` of the same key fetches it. No error surface beyond that.
- **R4:** The code-first example resolves `User.posts` and `Post.author` through loaders and a test asserts the number of batched lookups. No error surface.

## Early proof point

Task fn-4-loader-caching-and-a-time-based-idle.1 validates that caching fits the current shared-batch design. If it fails, re-evaluate the cache placement before adding the idle window.

## Boundaries

- No eviction policy, TTL or size cap: the cache lives as long as the loader.
- No request-scoping machinery in the executor; scoping is done by where the loader is constructed.
- The loader stays runtime-agnostic.

## Quick commands

```bash
cargo test -p wireql-loader && cargo test -p blog-app
```
