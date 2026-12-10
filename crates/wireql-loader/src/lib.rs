//! Batches keyed lookups made by resolvers that run concurrently.
//!
//! Without batching, a query like `users { posts { title } }` asks the
//! database for posts once per user. With a [`Loader`], every `posts`
//! resolver asks the loader for its user id, and the loader makes one call
//! for all of them.
//!
//! ```ignore
//! let posts_by_author = Loader::new(|author_ids: Vec<u64>| async move {
//!     // one query for the whole batch
//!     db.posts_where_author_in(&author_ids).await   // -> HashMap<u64, Vec<Post>>
//! });
//!
//! // in a resolver:
//! let posts = posts_by_author.load(user.id).await?.unwrap_or_default();
//! ```
//!
//! A batch is sent as soon as one of these holds:
//!
//! * **Idle:** no new key arrived since the waiting callers were last polled.
//!   Every caller that can add a key has done so, and waiting longer would
//!   gain nothing. With [`idle`](Loader::idle) set, the batch instead waits
//!   until no key has arrived for that long, which also catches resolvers
//!   that await something else before they load.
//! * **Limit:** the batch holds [`max_batch`](Loader::max_batch) keys.
//! * **Timeout:** the batch has been open for [`max_wait`](Loader::max_wait),
//!   even though keys are still arriving.
//!
//! The loader needs no timer and no particular runtime.
//!
//! By default it does not cache: every batch calls the batch function, and a
//! key is only deduplicated within its batch. [`cached`](Loader::cached)
//! makes a loader remember what it has loaded. Build such a loader per
//! request, so one request sees one consistent value per key and nothing
//! outlives it.

use std::collections::{HashMap, HashSet};
use std::future::Future;
use std::hash::Hash;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll};
use std::time::{Duration, Instant};

use futures_util::future::{BoxFuture, FutureExt, Shared};

type BatchResult<K, V> = Arc<Result<HashMap<K, V>, String>>;
type BatchFn<K, V> = dyn Fn(Vec<K>) -> BoxFuture<'static, Result<HashMap<K, V>, String>> + Send + Sync;

/// See the [crate documentation](crate). Cloning is cheap and clones share
/// their batches.
pub struct Loader<K, V> {
    inner: Arc<Inner<K, V>>,
}

impl<K, V> Clone for Loader<K, V> {
    fn clone(&self) -> Self {
        Loader { inner: self.inner.clone() }
    }
}

struct Inner<K, V> {
    batch_fn: Box<BatchFn<K, V>>,
    max_batch: usize,
    max_wait: Duration,
    /// Zero: a batch is idle when no key arrived since the last poll.
    idle: Duration,
    /// The batch that is still collecting keys, if any.
    open: Mutex<Option<Arc<Batch<K, V>>>>,
    /// Present when the loader caches.
    cache: Option<Mutex<Cache<K, V>>>,
}

type SharedBatch<K, V> = Shared<BoxFuture<'static, BatchResult<K, V>>>;

struct Cache<K, V> {
    /// Loaded keys. `None` is a key the batch function returned nothing for.
    done: HashMap<K, Option<V>>,
    /// Keys in a batch that was sent and has not been stored in `done` yet.
    in_flight: HashMap<K, SharedBatch<K, V>>,
}

struct Batch<K, V> {
    state: Mutex<State<K, V>>,
}

enum State<K, V> {
    Collecting { keys: Vec<K>, seen: HashSet<K>, opened: Instant, last_key: Instant },
    /// Sent. Every caller of the batch awaits a clone of this future.
    Sent(SharedBatch<K, V>),
}

impl<K, V> Loader<K, V>
where
    K: Eq + Hash + Clone + Send + Sync + 'static,
    V: Clone + Send + Sync + 'static,
{
    /// Create a loader from a function that fetches many keys at once.
    ///
    /// The function returns a map from key to value. Keys it leaves out are
    /// reported to their callers as `None`. For one-to-many lookups, make the
    /// value a `Vec`.
    pub fn new<F, Fut>(batch_fn: F) -> Self
    where
        F: Fn(Vec<K>) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Result<HashMap<K, V>, String>> + Send + 'static,
    {
        Loader {
            inner: Arc::new(Inner {
                batch_fn: Box::new(move |keys| batch_fn(keys).boxed()),
                max_batch: 1000,
                max_wait: Duration::from_millis(10),
                idle: Duration::ZERO,
                open: Mutex::new(None),
                cache: None,
            }),
        }
    }

    /// The most keys sent in one batch. Default 1000.
    ///
    /// # Panics
    /// If the loader has already been cloned.
    pub fn max_batch(mut self, keys: usize) -> Self {
        self.config().max_batch = keys.max(1);
        self
    }

    /// The longest a batch stays open while keys keep arriving. Default 10 ms.
    ///
    /// # Panics
    /// If the loader has already been cloned.
    pub fn max_wait(mut self, wait: Duration) -> Self {
        self.config().max_wait = wait;
        self
    }

    /// Send a batch once no key has arrived for `window`, instead of as soon
    /// as the waiting callers have all been polled. Default: zero, which
    /// means the poll-based check.
    ///
    /// Use it when resolvers await something else before they call `load`:
    /// their keys arrive a little later and would otherwise miss the batch.
    /// The window is added to the latency of every batch, and the callers
    /// keep the executor busy while they wait, so keep it short (around a
    /// millisecond). [`max_wait`](Loader::max_wait) still bounds the total.
    ///
    /// # Panics
    /// If the loader has already been cloned.
    pub fn idle(mut self, window: Duration) -> Self {
        self.config().idle = window;
        self
    }

    /// Remember loaded values for as long as the loader lives: a key is
    /// fetched once, whether it is asked for again in the same batch, in a
    /// later one, or while its batch is still running. A key the batch
    /// function returned nothing for is remembered as missing. A failed
    /// batch is not remembered.
    ///
    /// Build a cached loader per request.
    ///
    /// # Panics
    /// If the loader has already been cloned.
    pub fn cached(mut self) -> Self {
        self.config().cache = Some(Mutex::new(Cache { done: HashMap::new(), in_flight: HashMap::new() }));
        self
    }

    /// Put a value into the cache, so `key` is not fetched. Replaces what
    /// the cache holds for `key`. Does nothing on a loader that is not
    /// [`cached`](Loader::cached).
    pub fn prime(&self, key: K, value: V) {
        if let Some(cache) = &self.inner.cache {
            let mut cache = cache.lock().unwrap();
            cache.in_flight.remove(&key);
            cache.done.insert(key, Some(value));
        }
    }

    /// Forget `key`: its next `load` fetches it again.
    pub fn clear(&self, key: &K) {
        if let Some(cache) = &self.inner.cache {
            let mut cache = cache.lock().unwrap();
            cache.done.remove(key);
            cache.in_flight.remove(key);
        }
    }

    /// Forget every key.
    pub fn clear_all(&self) {
        if let Some(cache) = &self.inner.cache {
            let mut cache = cache.lock().unwrap();
            cache.done.clear();
            cache.in_flight.clear();
        }
    }

    fn config(&mut self) -> &mut Inner<K, V> {
        Arc::get_mut(&mut self.inner).expect("configure a Loader before cloning it")
    }

    /// Load the value for one key, as part of a batch.
    ///
    /// Returns `Ok(None)` when the batch function returned no value for the
    /// key, and `Err` when the batch function failed.
    pub async fn load(&self, key: K) -> Result<Option<V>, String> {
        let inner = &*self.inner;

        // A cached loader may already have the key, or be fetching it.
        if let Some(cache) = &inner.cache {
            let in_flight = {
                let cache = cache.lock().unwrap();
                if let Some(value) = cache.done.get(&key) {
                    return Ok(value.clone());
                }
                cache.in_flight.get(&key).cloned()
            };
            if let Some(sent) = in_flight {
                return self.finish(key, sent).await;
            }
        }

        // Join the open batch, or open one.
        let batch = {
            let mut open = inner.open.lock().unwrap();
            let batch = open
                .get_or_insert_with(|| {
                    Arc::new(Batch {
                        state: Mutex::new(State::Collecting {
                            keys: Vec::new(),
                            seen: HashSet::new(),
                            opened: Instant::now(),
                            last_key: Instant::now(),
                        }),
                    })
                })
                .clone();
            let full = match &mut *batch.state.lock().unwrap() {
                State::Collecting { keys, seen, last_key, .. } => {
                    if seen.insert(key.clone()) {
                        keys.push(key.clone());
                        *last_key = Instant::now();
                    }
                    keys.len() >= inner.max_batch
                }
                // A sent batch is never left in `open`.
                State::Sent(_) => false,
            };
            if full {
                // Later keys start a new batch.
                *open = None;
            }
            batch
        };

        // Wait until the batch should be sent. Each caller of the batch runs
        // this loop; whichever sees a reason first sends it.
        let mut keys_at_last_check = 0;
        let sent = loop {
            {
                let mut open = inner.open.lock().unwrap();
                let mut state = batch.state.lock().unwrap();
                match &mut *state {
                    State::Sent(shared) => break shared.clone(),
                    State::Collecting { keys, opened, last_key, .. } => {
                        let idle = if inner.idle.is_zero() {
                            keys.len() == keys_at_last_check
                        } else {
                            last_key.elapsed() >= inner.idle
                        };
                        let full = keys.len() >= inner.max_batch;
                        let timed_out = opened.elapsed() >= inner.max_wait;
                        if idle || full || timed_out {
                            let keys = std::mem::take(keys);
                            let request = (inner.batch_fn)(keys.clone());
                            let shared = async move { Arc::new(request.await) }.boxed().shared();
                            if let Some(cache) = &inner.cache {
                                let mut cache = cache.lock().unwrap();
                                for key in keys {
                                    cache.in_flight.insert(key, shared.clone());
                                }
                            }
                            *state = State::Sent(shared.clone());
                            if open.as_ref().is_some_and(|o| Arc::ptr_eq(o, &batch)) {
                                *open = None;
                            }
                            break shared;
                        }
                        keys_at_last_check = keys.len();
                    }
                }
            }
            // Let every other task that is ready run, so it can add its key.
            YieldNow(false).await;
        };

        self.finish(key, sent).await
    }

    /// Wait for a sent batch and pick out one key's value.
    async fn finish(&self, key: K, sent: SharedBatch<K, V>) -> Result<Option<V>, String> {
        let result = sent.clone().await;
        let value = match &*result {
            Ok(values) => Ok(values.get(&key).cloned()),
            Err(message) => Err(message.clone()),
        };
        if let Some(cache) = &self.inner.cache {
            let mut cache = cache.lock().unwrap();
            // Only the batch the cache still expects may store its result:
            // after `clear` or `prime`, a batch that was running is stale.
            if cache.in_flight.get(&key).is_some_and(|current| current.ptr_eq(&sent)) {
                cache.in_flight.remove(&key);
                if let Ok(value) = &value {
                    cache.done.insert(key, value.clone());
                }
            }
        }
        value
    }

    /// Load several keys. The result has one entry per key, in order.
    pub async fn load_many(&self, keys: impl IntoIterator<Item = K>) -> Result<Vec<Option<V>>, String> {
        futures_util::future::join_all(keys.into_iter().map(|key| self.load(key))).await.into_iter().collect()
    }
}

/// Returns `Pending` once, asking to be polled again right away.
struct YieldNow(bool);

impl Future for YieldNow {
    type Output = ();

    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<()> {
        if self.0 {
            return Poll::Ready(());
        }
        self.0 = true;
        cx.waker().wake_by_ref();
        Poll::Pending
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use futures_util::future::join_all;

    /// A loader that doubles its keys and records the size of every batch.
    fn doubler() -> (Loader<u32, u32>, Arc<Mutex<Vec<usize>>>) {
        let batches = Arc::new(Mutex::new(Vec::new()));
        let log = batches.clone();
        let loader = Loader::new(move |keys: Vec<u32>| {
            let log = log.clone();
            async move {
                log.lock().unwrap().push(keys.len());
                Ok(keys.into_iter().filter(|k| *k != 13).map(|k| (k, k * 2)).collect())
            }
        });
        (loader, batches)
    }

    #[tokio::test]
    async fn concurrent_loads_share_one_batch() {
        for n in [1u32, 5, 100, 2000] {
            let (loader, batches) = doubler();
            let loader = loader.max_batch(10_000);
            let values = join_all((0..n).map(|k| loader.load(k))).await;
            assert!(values.iter().enumerate().all(|(k, v)| *v == Ok(Some(k as u32 * 2)) || k == 13));
            assert_eq!(*batches.lock().unwrap(), [n as usize], "{n} keys");
        }
    }

    #[tokio::test]
    async fn sequential_loads_do_not_wait_for_each_other() {
        let (loader, batches) = doubler();
        assert_eq!(loader.load(1).await, Ok(Some(2)));
        assert_eq!(loader.load(2).await, Ok(Some(4)));
        assert_eq!(*batches.lock().unwrap(), [1, 1]);
    }

    #[tokio::test]
    async fn batch_limit_splits_batches() {
        let (loader, batches) = doubler();
        let loader = loader.max_batch(10);
        let values = join_all((100..195).map(|k| loader.load(k))).await;
        assert!(values.iter().all(|v| matches!(v, Ok(Some(_)))));
        assert_eq!(*batches.lock().unwrap(), [10, 10, 10, 10, 10, 10, 10, 10, 10, 5]);
    }

    #[tokio::test]
    async fn timeout_sends_without_waiting_for_idle() {
        // With no time allowed, the first caller to check sends at once,
        // before the others have added their keys.
        let (loader, batches) = doubler();
        let loader = loader.max_wait(Duration::ZERO);
        let values = join_all((0..5).map(|k| loader.load(k))).await;
        assert_eq!(values, [Ok(Some(0)), Ok(Some(2)), Ok(Some(4)), Ok(Some(6)), Ok(Some(8))]);
        assert!(batches.lock().unwrap().len() > 1);
    }

    #[tokio::test]
    async fn duplicates_missing_keys_and_load_many() {
        let (loader, batches) = doubler();
        let values = loader.load_many([7, 13, 7, 8]).await;
        assert_eq!(values, Ok(vec![Some(14), None, Some(14), Some(16)]));
        assert_eq!(*batches.lock().unwrap(), [3]); // 7 is sent once
    }

    #[tokio::test]
    async fn a_failed_batch_fails_every_caller() {
        let loader: Loader<u32, u32> = Loader::new(|_| async { Err("database is down".to_string()) });
        let values = join_all((0..3).map(|k| loader.load(k))).await;
        assert!(values.iter().all(|v| *v == Err("database is down".to_string())));
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn works_across_tasks() {
        let (loader, _) = doubler();
        let tasks: Vec<_> = (0..50u32)
            .map(|k| {
                let loader = loader.clone();
                tokio::spawn(async move { loader.load(k).await })
            })
            .collect();
        for (k, task) in tasks.into_iter().enumerate() {
            // The test loader has no value for key 13.
            let expected = if k == 13 { None } else { Some(k as u32 * 2) };
            assert_eq!(task.await.unwrap(), Ok(expected));
        }
    }

    /// Like `doubler`, but cached, logging the keys of every batch, and
    /// failing every batch while `fail` is set.
    #[allow(clippy::type_complexity)]
    fn cached() -> (Loader<u32, u32>, Arc<Mutex<Vec<Vec<u32>>>>, Arc<Mutex<bool>>) {
        let batches = Arc::new(Mutex::new(Vec::new()));
        let fail = Arc::new(Mutex::new(false));
        let (log, failing) = (batches.clone(), fail.clone());
        let loader = Loader::new(move |mut keys: Vec<u32>| {
            let (log, failing) = (log.clone(), failing.clone());
            async move {
                keys.sort();
                log.lock().unwrap().push(keys.clone());
                if *failing.lock().unwrap() {
                    return Err("database is down".to_string());
                }
                Ok(keys.into_iter().filter(|k| *k != 13).map(|k| (k, k * 2)).collect())
            }
        })
        .cached();
        (loader, batches, fail)
    }

    #[tokio::test]
    async fn cached_keys_are_fetched_once() {
        let (loader, batches, _) = cached();
        // Twice in one batch, then again in later batches.
        assert_eq!(join_all([loader.load(1), loader.load(1), loader.load(2)]).await, [Ok(Some(2)), Ok(Some(2)), Ok(Some(4))]);
        assert_eq!(loader.load(1).await, Ok(Some(2)));
        assert_eq!(join_all([loader.load(2), loader.load(3)]).await, [Ok(Some(4)), Ok(Some(6))]);
        assert_eq!(*batches.lock().unwrap(), [vec![1, 2], vec![3]]);

        // A key the batch function has no value for is remembered as missing.
        assert_eq!(loader.load(13).await, Ok(None));
        assert_eq!(loader.load(13).await, Ok(None));
        assert_eq!(batches.lock().unwrap().len(), 3);
    }

    #[tokio::test]
    async fn uncached_loader_fetches_every_time() {
        let (loader, batches) = doubler();
        loader.prime(1, 99); // no cache: no effect
        assert_eq!(loader.load(1).await, Ok(Some(2)));
        assert_eq!(loader.load(1).await, Ok(Some(2)));
        assert_eq!(*batches.lock().unwrap(), [1, 1]);
    }

    #[tokio::test]
    async fn key_asked_for_while_its_batch_runs_is_not_fetched_again() {
        let gate = Arc::new(tokio::sync::Notify::new());
        let batches = Arc::new(Mutex::new(0));
        let (wait, count) = (gate.clone(), batches.clone());
        let loader: Loader<u32, u32> = Loader::new(move |keys: Vec<u32>| {
            let (wait, count) = (wait.clone(), count.clone());
            async move {
                *count.lock().unwrap() += 1;
                wait.notified().await;
                Ok(keys.into_iter().map(|k| (k, k * 2)).collect())
            }
        })
        .cached();

        let first = tokio::spawn({
            let loader = loader.clone();
            async move { loader.load(7).await }
        });
        while *batches.lock().unwrap() == 0 {
            tokio::task::yield_now().await;
        }
        // The batch holding key 7 is running. A second caller waits for it.
        let second = tokio::spawn({
            let loader = loader.clone();
            async move { loader.load(7).await }
        });
        for _ in 0..50 {
            tokio::task::yield_now().await;
        }
        gate.notify_one();
        assert_eq!(first.await.unwrap(), Ok(Some(14)));
        assert_eq!(second.await.unwrap(), Ok(Some(14)));
        assert_eq!(*batches.lock().unwrap(), 1);
    }

    #[tokio::test]
    async fn prime_and_clear() {
        let (loader, batches, _) = cached();
        loader.prime(5, 500);
        assert_eq!(loader.load(5).await, Ok(Some(500)));
        assert!(batches.lock().unwrap().is_empty());

        loader.clear(&5);
        assert_eq!(loader.load(5).await, Ok(Some(10)));
        assert_eq!(loader.load(6).await, Ok(Some(12)));
        loader.clear_all();
        assert_eq!(join_all([loader.load(5), loader.load(6)]).await, [Ok(Some(10)), Ok(Some(12))]);
        assert_eq!(*batches.lock().unwrap(), [vec![5], vec![6], vec![5, 6]]);
    }

    #[tokio::test]
    async fn failed_batch_is_not_cached() {
        let (loader, batches, fail) = cached();
        *fail.lock().unwrap() = true;
        assert_eq!(loader.load(1).await, Err("database is down".to_string()));
        *fail.lock().unwrap() = false;
        assert_eq!(loader.load(1).await, Ok(Some(2)));
        assert_eq!(*batches.lock().unwrap(), [vec![1], vec![1]]);
    }

    #[tokio::test]
    async fn dropped_waiters_leave_the_loader_usable() {
        for cache in [false, true] {
            let (loader, batches) = doubler();
            let loader = if cache { loader.cached() } else { loader };

            // Polled once (the key joins a batch), then dropped before the batch is sent.
            let mut waiting = Box::pin(loader.load(1));
            assert!(futures_util::poll!(&mut waiting).is_pending());
            drop(waiting);
            assert!(batches.lock().unwrap().is_empty());

            assert_eq!(loader.load(1).await, Ok(Some(2)), "cache: {cache}");
            assert_eq!(loader.load(2).await, Ok(Some(4)));
            assert_eq!(batches.lock().unwrap().len(), 2);
        }
    }

    #[tokio::test]
    async fn waiter_dropped_while_the_batch_runs() {
        let (loader, batches, _) = cached();
        let gate = Arc::new(tokio::sync::Notify::new());
        let (wait, log) = (gate.clone(), batches.clone());
        let loader2: Loader<u32, u32> = Loader::new(move |keys: Vec<u32>| {
            let (wait, log) = (wait.clone(), log.clone());
            async move {
                log.lock().unwrap().push(keys.clone());
                wait.notified().await;
                Ok(keys.into_iter().map(|k| (k, k * 2)).collect())
            }
        })
        .cached();
        drop(loader);

        // Poll until the batch is sent and parked on the gate, then drop the only waiter.
        let mut waiting = Box::pin(loader2.load(3));
        while batches.lock().unwrap().is_empty() {
            assert!(futures_util::poll!(&mut waiting).is_pending());
        }
        drop(waiting);

        // The next caller picks the running batch up and finishes it.
        gate.notify_one();
        assert_eq!(loader2.load(3).await, Ok(Some(6)));
        assert_eq!(loader2.load(3).await, Ok(Some(6)));
        assert_eq!(*batches.lock().unwrap(), [vec![3]]);
    }

    /// Resolvers that do something else first, then load.
    async fn late_loads(loader: &Loader<u32, u32>, n: u32) -> Vec<Result<Option<u32>, String>> {
        join_all((0..n).map(|k| async move {
            // Whole milliseconds: the timer does not resolve less.
            tokio::time::sleep(Duration::from_millis(k as u64 % 5)).await;
            loader.load(k).await
        }))
        .await
    }

    #[tokio::test]
    async fn idle_window_collects_keys_that_arrive_late() {
        // Without a window the late keys miss the first batch.
        let (loader, batches) = doubler();
        late_loads(&loader, 20).await;
        assert!(batches.lock().unwrap().len() > 1);

        let (loader, batches) = doubler();
        let loader = loader.idle(Duration::from_millis(20)).max_wait(Duration::from_secs(5));
        let values = late_loads(&loader, 20).await;
        assert!(values.iter().enumerate().all(|(k, v)| *v == Ok(Some(k as u32 * 2)) || k == 13));
        assert_eq!(*batches.lock().unwrap(), [20]);
    }

    #[tokio::test]
    async fn idle_window_respects_limit_and_timeout() {
        // The limit still splits.
        let (loader, batches) = doubler();
        let loader = loader.idle(Duration::from_millis(20)).max_wait(Duration::from_secs(5)).max_batch(8);
        late_loads(&loader, 20).await;
        assert_eq!(batches.lock().unwrap().iter().sum::<usize>(), 20);
        assert!(batches.lock().unwrap().iter().all(|n| *n <= 8));

        // `max_wait` sends a batch even though the idle window never closes.
        let (loader, batches) = doubler();
        let loader = loader.idle(Duration::from_secs(60)).max_wait(Duration::from_millis(5));
        let started = Instant::now();
        assert_eq!(loader.load(1).await, Ok(Some(2)));
        assert!(started.elapsed() < Duration::from_secs(5));
        assert_eq!(*batches.lock().unwrap(), [1]);

        // A zero window is the default behaviour.
        let (loader, batches) = doubler();
        let loader = loader.idle(Duration::ZERO).max_batch(10_000);
        join_all((0..50).map(|k| loader.load(k))).await;
        assert_eq!(*batches.lock().unwrap(), [50]);
    }
}
