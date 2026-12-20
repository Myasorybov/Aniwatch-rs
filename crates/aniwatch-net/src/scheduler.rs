use std::future::Future;
use std::sync::atomic::{AtomicU16, Ordering};
use std::sync::Arc;

use aniwatch_types::LoadPriority;
use tokio::sync::Semaphore;
use tokio_util::sync::CancellationToken;

use crate::error::NetError;

/// Bounded concurrency lanes for network operations.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum RequestLane {
    ApiCritical = 0,
    ImageVisible = 1,
    ImagePrefetch = 2,
    ApiBackground = 3,
}

impl From<LoadPriority> for RequestLane {
    #[inline]
    fn from(priority: LoadPriority) -> Self {
        match priority {
            LoadPriority::Visible => Self::ImageVisible,
            LoadPriority::Preload | LoadPriority::Background => Self::ImagePrefetch,
        }
    }
}

/// Bounded per-lane concurrency scheduler with immediate cancellation support.
#[derive(Debug)]
pub struct PriorityScheduler {
    api_critical: Arc<Semaphore>,
    image_visible: Arc<Semaphore>,
    image_prefetch: Arc<Semaphore>,
    api_background: Arc<Semaphore>,
    in_flight: AtomicU16,
}

impl Default for PriorityScheduler {
    fn default() -> Self {
        Self::new()
    }
}

struct InFlightGuard<'a> {
    counter: &'a AtomicU16,
}

impl Drop for InFlightGuard<'_> {
    fn drop(&mut self) {
        self.counter.fetch_sub(1, Ordering::Relaxed);
    }
}

impl PriorityScheduler {
    pub const API_CRITICAL_LIMIT: usize = 4;
    pub const API_BACKGROUND_LIMIT: usize = 4;
    pub const IMAGE_VISIBLE_LIMIT: usize = 8;
    pub const IMAGE_PREFETCH_LIMIT: usize = 4;

    #[must_use]
    pub fn new() -> Self {
        Self::with_limits(
            Self::API_CRITICAL_LIMIT,
            Self::IMAGE_VISIBLE_LIMIT,
            Self::IMAGE_PREFETCH_LIMIT,
        )
    }

    #[must_use]
    pub fn with_limits(api_critical: usize, image_visible: usize, image_prefetch: usize) -> Self {
        Self {
            api_critical: Arc::new(Semaphore::new(api_critical.max(1))),
            image_visible: Arc::new(Semaphore::new(image_visible.max(1))),
            image_prefetch: Arc::new(Semaphore::new(image_prefetch.max(1))),
            api_background: Arc::new(Semaphore::new(Self::API_BACKGROUND_LIMIT)),
            in_flight: AtomicU16::new(0),
        }
    }

    #[must_use]
    pub fn in_flight(&self) -> u16 {
        self.in_flight.load(Ordering::Relaxed)
    }

    fn semaphore(&self, lane: RequestLane) -> &Arc<Semaphore> {
        match lane {
            RequestLane::ApiCritical => &self.api_critical,
            RequestLane::ImageVisible => &self.image_visible,
            RequestLane::ImagePrefetch => &self.image_prefetch,
            RequestLane::ApiBackground => &self.api_background,
        }
    }

    /// Runs `work` inside the bounded concurrency `lane`, aborting immediately if
    /// `cancel` is triggered before acquiring a permit or while `work` is running.
    pub async fn run<F, Fut, T>(
        &self,
        lane: RequestLane,
        cancel: &CancellationToken,
        work: F,
    ) -> Result<T, NetError>
    where
        F: FnOnce() -> Fut,
        Fut: Future<Output = Result<T, NetError>>,
    {
        if cancel.is_cancelled() {
            return Err(NetError::Cancelled);
        }

        let sem = self.semaphore(lane);
        let _permit = tokio::select! {
            biased;
            () = cancel.cancelled() => return Err(NetError::Cancelled),
            permit = sem.acquire() => permit.map_err(|_| NetError::Cancelled)?,
        };

        self.in_flight.fetch_add(1, Ordering::Relaxed);
        let _guard = InFlightGuard {
            counter: &self.in_flight,
        };

        let fut = work();
        tokio::select! {
            biased;
            () = cancel.cancelled() => Err(NetError::Cancelled),
            res = fut => res,
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::Duration;

    use super::*;

    #[tokio::test]
    async fn enforces_lane_concurrency_limits() {
        let scheduler = Arc::new(PriorityScheduler::new());
        let active = Arc::new(AtomicUsize::new(0));
        let max_seen = Arc::new(AtomicUsize::new(0));
        let cancel = CancellationToken::new();

        let mut handles = Vec::with_capacity(PriorityScheduler::IMAGE_PREFETCH_LIMIT + 4);
        for _ in 0..(PriorityScheduler::IMAGE_PREFETCH_LIMIT + 4) {
            let sched = Arc::clone(&scheduler);
            let active = Arc::clone(&active);
            let max_seen = Arc::clone(&max_seen);
            let cancel = cancel.clone();
            handles.push(tokio::spawn(async move {
                sched
                    .run(RequestLane::ImagePrefetch, &cancel, || async {
                        let now = active.fetch_add(1, Ordering::SeqCst) + 1;
                        max_seen.fetch_max(now, Ordering::SeqCst);
                        tokio::time::sleep(Duration::from_millis(20)).await;
                        active.fetch_sub(1, Ordering::SeqCst);
                        Ok(())
                    })
                    .await
            }));
        }

        for h in handles {
            h.await.unwrap().unwrap();
        }

        assert!(max_seen.load(Ordering::SeqCst) <= PriorityScheduler::IMAGE_PREFETCH_LIMIT);
        assert_eq!(scheduler.in_flight(), 0);
    }

    #[tokio::test]
    async fn cancels_immediately_before_and_during_fetch() {
        let scheduler = Arc::new(PriorityScheduler::new());

        // 1. Pre-cancelled token never executes work.
        let pre_cancel = CancellationToken::new();
        pre_cancel.cancel();
        let ran = Arc::new(AtomicUsize::new(0));
        let ran_clone = Arc::clone(&ran);
        let res: Result<(), NetError> = scheduler
            .run(RequestLane::ImageVisible, &pre_cancel, || async move {
                ran_clone.fetch_add(1, Ordering::SeqCst);
                Ok(())
            })
            .await;
        assert_eq!(res, Err(NetError::Cancelled));
        assert_eq!(ran.load(Ordering::SeqCst), 0);

        // 2. Cancelled mid-flight aborts immediately.
        let mid_cancel = CancellationToken::new();
        let trigger = mid_cancel.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(15)).await;
            trigger.cancel();
        });

        let res: Result<(), NetError> = scheduler
            .run(RequestLane::ImageVisible, &mid_cancel, || async {
                tokio::time::sleep(Duration::from_secs(10)).await;
                Ok(())
            })
            .await;
        assert_eq!(res, Err(NetError::Cancelled));
        assert_eq!(scheduler.in_flight(), 0);
    }

    #[tokio::test]
    async fn background_lane_saturation_does_not_block_api_critical() {
        let scheduler = PriorityScheduler::new();
        let _bg_permits = scheduler
            .api_background
            .acquire_many(PriorityScheduler::API_BACKGROUND_LIMIT as u32)
            .await
            .unwrap();
        let cancel = CancellationToken::new();
        let val = scheduler
            .run(RequestLane::ApiCritical, &cancel, || async { Ok(42u32) })
            .await
            .unwrap();
        assert_eq!(val, 42);
    }
}
