use std::collections::HashMap;
use std::future::Future;
use std::hash::Hash;

use parking_lot::Mutex;
use tokio::sync::watch;

use crate::error::NetError;

type FlightRx<V> = watch::Receiver<Option<Result<V, NetError>>>;

/// Deduplicates concurrent identical async requests without holding locks across `.await`.
pub struct Singleflight<K, V> {
    in_flight: Mutex<HashMap<K, FlightRx<V>>>,
}

impl<K, V> Default for Singleflight<K, V>
where
    K: Eq + Hash,
{
    fn default() -> Self {
        Self::new()
    }
}

impl<K, V> Singleflight<K, V>
where
    K: Eq + Hash,
{
    #[must_use]
    pub fn new() -> Self {
        Self {
            in_flight: Mutex::new(HashMap::new()),
        }
    }

    #[must_use]
    pub fn in_flight_count(&self) -> usize {
        self.in_flight.lock().len()
    }
}

struct LeaderGuard<'a, K: Eq + Hash, V> {
    map: &'a Mutex<HashMap<K, FlightRx<V>>>,
    key: Option<K>,
}

impl<K: Eq + Hash, V> Drop for LeaderGuard<'_, K, V> {
    fn drop(&mut self) {
        if let Some(key) = self.key.take() {
            self.map.lock().remove(&key);
        }
    }
}

impl<K, V> Singleflight<K, V>
where
    K: Eq + Hash + Clone,
    V: Clone,
{
    /// Executes `work` if no request for `key` is currently in flight; otherwise awaits
    /// the in-flight leader's result and clones it.
    pub async fn execute<F>(&self, key: K, work: F) -> Result<V, NetError>
    where
        F: Future<Output = Result<V, NetError>>,
    {
        enum Role<V> {
            Leader(watch::Sender<Option<Result<V, NetError>>>),
            Follower(FlightRx<V>),
        }

        let role = {
            let mut map = self.in_flight.lock();
            if let Some(rx) = map.get(&key) {
                Role::Follower(rx.clone())
            } else {
                let (tx, rx) = watch::channel(None);
                map.insert(key.clone(), rx);
                Role::Leader(tx)
            }
        };

        match role {
            Role::Follower(mut rx) => loop {
                if let Some(res) = rx.borrow().as_ref() {
                    return res.clone();
                }
                if rx.changed().await.is_err() {
                    return Err(NetError::SingleflightClosed);
                }
            },
            Role::Leader(tx) => {
                let mut guard = LeaderGuard {
                    map: &self.in_flight,
                    key: Some(key),
                };
                let res = work.await;
                if let Some(k) = guard.key.take() {
                    self.in_flight.lock().remove(&k);
                }
                if tx.receiver_count() > 0 {
                    let _ = tx.send(Some(res.clone()));
                }
                res
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;
    use std::time::Duration;

    use super::*;

    #[tokio::test]
    async fn deduplicates_concurrent_requests() {
        let sf = Arc::new(Singleflight::<&'static str, u32>::new());
        let calls = Arc::new(AtomicUsize::new(0));

        let mut handles = Vec::with_capacity(16);
        for _ in 0..16 {
            let sf = Arc::clone(&sf);
            let calls = Arc::clone(&calls);
            handles.push(tokio::spawn(async move {
                sf.execute("home", async move {
                    calls.fetch_add(1, Ordering::SeqCst);
                    tokio::time::sleep(Duration::from_millis(25)).await;
                    Ok(42)
                })
                .await
            }));
        }

        for h in handles {
            let val = h.await.expect("join").expect("singleflight ok");
            assert_eq!(val, 42);
        }
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        assert_eq!(sf.in_flight_count(), 0);
    }

    #[tokio::test]
    async fn sequential_requests_run_again_after_completion() {
        let sf = Singleflight::<u32, u32>::new();
        let calls = AtomicUsize::new(0);

        let a = sf
            .execute(1, async {
                Ok(calls.fetch_add(1, Ordering::SeqCst) as u32 + 1)
            })
            .await
            .unwrap();
        let b = sf
            .execute(1, async {
                Ok(calls.fetch_add(1, Ordering::SeqCst) as u32 + 1)
            })
            .await
            .unwrap();

        assert_eq!(a, 1);
        assert_eq!(b, 2);
        assert_eq!(calls.load(Ordering::SeqCst), 2);
    }

    #[tokio::test]
    async fn leader_cancellation_cleans_up_map() {
        let sf = Arc::new(Singleflight::<u32, u32>::new());
        let sf_clone = Arc::clone(&sf);

        let leader = tokio::spawn(async move {
            let _ = sf_clone
                .execute(7, async {
                    tokio::time::sleep(Duration::from_secs(10)).await;
                    Ok(1)
                })
                .await;
        });

        tokio::time::sleep(Duration::from_millis(10)).await;
        assert_eq!(sf.in_flight_count(), 1);
        leader.abort();
        let _ = leader.await;
        assert_eq!(sf.in_flight_count(), 0);
    }
}
