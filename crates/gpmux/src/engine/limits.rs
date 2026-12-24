//! Flow control for an admitted request or a single upstream dispatch.
use crate::cache::{Cache, CacheError, IncrementOutcome, Version};
use std::{sync::Arc, time::Duration};

#[derive(Debug, Clone)]
pub enum Limit {
    Rate {
        key: String,
        units: u64,
        ceiling: u64,
        period: Duration,
    },
    Concurrent {
        key: String,
        limit: u32,
        ttl: Duration,
    },
}

#[derive(Debug)]
pub enum Refusal {
    Limited(String),
    Backend(CacheError),
}

enum Held {
    Counter(Version, u64),
    Permit(Version, Duration),
}

#[must_use = "finish after dispatch, or cancel before dispatch"]
pub struct Admission {
    cache: Arc<dyn Cache>,
    acquired: Vec<(String, Held)>,
    dispatched: bool,
}

impl Admission {
    /// Pass only matched limits. A failed acquisition refunds earlier rate
    /// counters in the same generation and releases all held permits.
    pub async fn acquire(
        cache: Arc<dyn Cache>,
        limits: impl IntoIterator<Item = Limit>,
    ) -> Result<Self, Refusal> {
        let mut admission = Self {
            cache,
            acquired: Vec::new(),
            dispatched: false,
        };
        for limit in limits {
            if let Err(error) = admission.take(limit).await {
                admission.cancel().await.map_err(Refusal::Backend)?;
                return Err(error);
            }
        }
        Ok(admission)
    }

    /// Siblings use the existing sale and can wait for an in-flight call
    /// to release a shared permit. The caller enforces the request deadline.
    pub(super) async fn acquire_sibling(
        cache: Arc<dyn Cache>,
        limits: Vec<Limit>,
    ) -> Result<Self, Refusal> {
        if !limits.iter().any(|l| matches!(l, Limit::Concurrent { .. })) {
            return Self::acquire(cache, limits).await;
        }
        loop {
            let result = Self::acquire(cache.clone(), limits.iter().cloned()).await;
            // acquire refunded the other counters. Only concurrency can
            // improve as the other candidates finish, never retry a rate cap.
            if let Err(Refusal::Limited(key)) = &result
                && limits
                    .iter()
                    .any(|limit| matches!(limit,Limit::Concurrent {key:held,..} if key==held))
            {
                tokio::time::sleep(Duration::from_millis(25)).await;
            } else {
                return result;
            }
        }
    }

    async fn take(&mut self, limit: Limit) -> Result<(), Refusal> {
        let receipt = match limit {
            Limit::Rate {
                key,
                units,
                ceiling,
                period,
            } => {
                match self
                    .cache
                    .increment(&key, units, ceiling, period)
                    .await
                    .map_err(Refusal::Backend)?
                {
                    IncrementOutcome::Applied(counter) => {
                        (key, Held::Counter(counter.generation, units))
                    }
                    IncrementOutcome::Limited { .. } => return Err(Refusal::Limited(key)),
                }
            }
            Limit::Concurrent { key, limit, ttl } => {
                let Some(owner) = self
                    .cache
                    .acquire_permit(&key, limit, ttl)
                    .await
                    .map_err(Refusal::Backend)?
                else {
                    return Err(Refusal::Limited(key));
                };
                (key, Held::Permit(owner, ttl))
            }
        };
        self.acquired.push(receipt);
        Ok(())
    }

    pub(super) fn dispatched(&mut self) {
        self.dispatched = true;
    }

    /// Whether the concurrency permit of this limit is already held.
    pub(super) fn covers(&self, limit: &Limit) -> bool {
        let Limit::Concurrent { key, .. } = limit else {
            return false;
        };
        let mut acquired = self.acquired.iter();
        acquired.any(|(held, kind)| held == key && matches!(kind, Held::Permit(..)))
    }

    pub fn renewal_interval(&self) -> Option<Duration> {
        self.acquired
            .iter()
            .filter_map(|(_, h)| match h {
                Held::Permit(_, ttl) => Some(*ttl / 2),
                Held::Counter(..) => None,
            })
            .min()
    }

    /// False means the host must stop dispatching work under this permit.
    pub async fn renew(&self) -> Result<bool, CacheError> {
        for (key, held) in &self.acquired {
            if let Held::Permit(owner, ttl) = held
                && !self.cache.renew_permit(key, *owner, *ttl).await?
            {
                return Ok(false);
            }
        }
        Ok(true)
    }

    pub async fn cancel(self) -> Result<(), CacheError> {
        self.release(true).await
    }

    pub async fn finish(self) -> Result<(), CacheError> {
        self.release(false).await
    }

    async fn release(mut self, refund: bool) -> Result<(), CacheError> {
        release(&*self.cache, std::mem::take(&mut self.acquired), refund).await
    }
}

async fn release(
    cache: &dyn Cache,
    mut acquired: Vec<(String, Held)>,
    refund: bool,
) -> Result<(), CacheError> {
    let mut result = Ok(());
    while let Some((key, held)) = acquired.pop() {
        let released = match held {
            Held::Counter(version, units) if refund => {
                cache.decrement(&key, version, units).await.map(|_| ())
            }
            Held::Counter(..) => continue,
            Held::Permit(owner, _) => cache.release_permit(&key, owner).await.map(|_| ()),
        };
        result = result.and(released);
    }
    result
}

// Cancellation can happen while another limit or the ledger is being awaited.
// Remove a receipt before the await so an ambiguous release is never retried.
#[cfg(not(target_arch = "wasm32"))]
impl Drop for Admission {
    fn drop(&mut self) {
        if self.acquired.is_empty() {
            return;
        }
        if let Ok(handle) = tokio::runtime::Handle::try_current() {
            let refund = !self.dispatched;
            let cache = self.cache.clone();
            let acquired = std::mem::take(&mut self.acquired);
            handle.spawn(async move {
                if let Err(error) = release(&*cache, acquired, refund).await {
                    tracing::warn!(%error,"cancelled admission cleanup failed");
                }
            });
        }
    }
}
