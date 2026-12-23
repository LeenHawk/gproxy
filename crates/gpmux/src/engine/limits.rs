//! Flow control for an admitted request or a single upstream dispatch.
use crate::cache::{Cache, CacheError, IncrementOutcome, Version};
use std::time::Duration;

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
pub struct Admission<'a> {
    cache: &'a dyn Cache,
    acquired: Vec<(String, Held)>,
}

impl<'a> Admission<'a> {
    /// Pass only matched limits. A failed acquisition refunds earlier rate
    /// counters in the same generation and releases all held permits.
    pub async fn acquire(
        cache: &'a dyn Cache,
        limits: impl IntoIterator<Item = Limit>,
    ) -> Result<Self, Refusal> {
        let mut admission = Self {
            cache,
            acquired: Vec::new(),
        };
        for limit in limits {
            if let Err(error) = admission.take(limit).await {
                admission.cancel().await.map_err(Refusal::Backend)?;
                return Err(error);
            }
        }
        Ok(admission)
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

    async fn release(self, refund: bool) -> Result<(), CacheError> {
        let mut result = Ok(());
        for (key, held) in self.acquired {
            let released = match held {
                Held::Counter(version, units) if refund => {
                    self.cache.decrement(&key, version, units).await.map(|_| ())
                }
                Held::Counter(..) => continue,
                Held::Permit(owner, _) => self.cache.release_permit(&key, owner).await.map(|_| ()),
            };
            result = result.and(released);
        }
        result
    }
}
