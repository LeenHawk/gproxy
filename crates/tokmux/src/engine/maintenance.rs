//! One cleanup pass per shared cache interval. The lease also throttles
//! peers that start later. A slow pass renews it until the pass completes.
use super::capture::now_ms;
use crate::{
    cache::Cache,
    store::{LogStore, Retention},
};
use std::{num::NonZeroU64, sync::Arc, time::Duration};
use tokio::{
    task::JoinHandle,
    time::{sleep, timeout},
};

const LEASE: &str = "maintenance/observability";

/// Dropping this guard stops the loop. No permanent leader or per-instance ID.
pub struct Maintenance(JoinHandle<()>);

impl Maintenance {
    pub fn spawn(
        store: LogStore,
        cache: Arc<dyn Cache>,
        policy: Retention,
        interval_secs: NonZeroU64,
    ) -> Self {
        let interval = Duration::from_secs(interval_secs.get());
        Self(tokio::spawn(async move {
            loop {
                let owner = cache.acquire_lease(LEASE, interval).await;
                match owner {
                    Ok(Some(owner)) => {
                        let mut pass = std::pin::pin!(store.maintain(policy, now_ms()));
                        loop {
                            match timeout(interval / 2, &mut pass).await {
                                Ok(Ok(_)) => break,
                                Ok(Err(error)) => {
                                    tracing::warn!(%error,"log retention failed");
                                    break;
                                }
                                Err(_) => match cache.renew_permit(LEASE, owner, interval).await {
                                    Ok(true) => continue,
                                    Ok(false) => {
                                        tracing::warn!("lost log retention lease");
                                        break;
                                    }
                                    Err(error) => {
                                        tracing::warn!(%error,"log retention lease renewal failed");
                                        break;
                                    }
                                },
                            }
                        }
                    }
                    Ok(None) => {}
                    Err(error) => tracing::warn!(%error,"log retention lease unavailable"),
                }
                sleep(interval).await;
            }
        }))
    }
}

impl Drop for Maintenance {
    fn drop(&mut self) {
        self.0.abort();
    }
}
