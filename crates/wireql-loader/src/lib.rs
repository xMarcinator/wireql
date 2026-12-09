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
//!   gain nothing.
//! * **Limit:** the batch holds [`max_batch`](Loader::max_batch) keys.
//! * **Timeout:** the batch has been open for [`max_wait`](Loader::max_wait),
//!   even though keys are still arriving.
//!
//! The loader needs no timer and no particular runtime. It does not cache:
//! every batch calls the batch function, and a key is only deduplicated
//! within its batch.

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
    /// The batch that is still collecting keys, if any.
    open: Mutex<Option<Arc<Batch<K, V>>>>,
}

struct Batch<K, V> {
    state: Mutex<State<K, V>>,
}

enum State<K, V> {
    Collecting { keys: Vec<K>, seen: HashSet<K>, opened: Instant },
    /// Sent. Every caller of the batch awaits a clone of this future.
    Sent(Shared<BoxFuture<'static, BatchResult<K, V>>>),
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
                open: Mutex::new(None),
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

    fn config(&mut self) -> &mut Inner<K, V> {
        Arc::get_mut(&mut self.inner).expect("configure a Loader before cloning it")
    }

    /// Load the value for one key, as part of a batch.
    ///
    /// Returns `Ok(None)` when the batch function returned no value for the
    /// key, and `Err` when the batch function failed.
    pub async fn load(&self, key: K) -> Result<Option<V>, String> {
        let inner = &*self.inner;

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
                        }),
                    })
                })
                .clone();
            let full = match &mut *batch.state.lock().unwrap() {
                State::Collecting { keys, seen, .. } => {
                    if seen.insert(key.clone()) {
                        keys.push(key.clone());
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
                    State::Collecting { keys, opened, .. } => {
                        let idle = keys.len() == keys_at_last_check;
                        let full = keys.len() >= inner.max_batch;
                        let timed_out = opened.elapsed() >= inner.max_wait;
                        if idle || full || timed_out {
                            let request = (inner.batch_fn)(std::mem::take(keys));
                            let shared = async move { Arc::new(request.await) }.boxed().shared();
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

        match &*sent.await {
            Ok(values) => Ok(values.get(&key).cloned()),
            Err(message) => Err(message.clone()),
        }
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
}
