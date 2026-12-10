---
satisfies: [R4]
---
# fn-4-loader-caching-and-a-time-based-idle.3 Loaders in the code-first example and loader docs

## Description
Port the schema-first example's two loaders to the code-first backend and document caching and the idle window.

**Size:** S
**Files:** `example-code-first/app/src/lib.rs`, `example-code-first/app/tests/code_first.rs`, `README.md`
**Touches:** [example-code-first/app/**, README.md]

### Approach
- Follow `example/src/lib.rs:100-125` for loader construction and the lookup log.

### Investigation targets
**Required** (read before coding):
- `example/src/lib.rs:100`
- `example-code-first/app/src/lib.rs`

## Acceptance
- [ ] A test asserts the batched lookup counts for a nested query
- [ ] `cargo test -p blog-app` passes
- [ ] README batching section covers `.cached()`, `.idle()` and per-request construction

## Done summary
Code-first backend resolves User.posts and Post.author through loaders; test asserts [(posts_by_author, 2), (user_by_id, 2)]. README: idle window and a Caching section.

stage: plan-sync - skipped(config: planSync.enabled != true)
## Evidence
- Commits:
- Tests: cargo test -p blog-app
- PRs: