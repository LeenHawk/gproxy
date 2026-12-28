//! Synchronize a host's configuration across instances sharing a store.
//! Each host owns its watcher and applies snapshots to its local runtime.
use crate::{
    cache::{Cache, Subscription},
    store::{ConfigSnapshot, Result, Store},
};
use serde::{Serialize, de::DeserializeOwned};
use std::{sync::Arc, time::Duration};
use tokio::time::{sleep, timeout};

const TOPIC: &str = "config/revision";

#[derive(Clone)]
pub struct ConfigSync {
    store: Store,
    cache: Arc<dyn Cache>,
}

impl ConfigSync {
    pub fn new(store: Store, cache: Arc<dyn Cache>) -> Self {
        Self { store, cache }
    }

    /// The database commit is final even if publishing the hint fails.
    pub async fn save<T: Serialize>(&self, expected: i64, value: &T) -> Result<i64> {
        let revision = self.store.save_config(expected, value).await?;
        self.notify(revision).await;
        Ok(revision)
    }

    pub(crate) async fn notify(&self, revision: i64) {
        if let Err(error) = self
            .cache
            .publish(TOPIC, revision.to_be_bytes().to_vec())
            .await
        {
            tracing::warn!(revision, %error, "configuration saved, notification failed");
        }
    }

    /// A new subscription always starts with a check of the durable revision.
    pub fn watch(&self, poll_interval: Duration) -> ConfigWatch {
        ConfigWatch {
            sync: self.clone(),
            poll_interval,
            subscription: None,
            started: false,
        }
    }
}

pub struct ConfigWatch {
    sync: ConfigSync,
    poll_interval: Duration,
    subscription: Option<Box<dyn Subscription>>,
    started: bool,
}

impl ConfigWatch {
    /// Pass the revision the host successfully applied, or zero at startup.
    /// Missed notifications and broken subscriptions only delay convergence.
    pub async fn next<T: DeserializeOwned>(&mut self, applied: i64) -> Result<ConfigSnapshot<T>> {
        loop {
            if self.subscription.is_none() {
                match self.sync.cache.subscribe(TOPIC).await {
                    Ok(sub) => self.subscription = Some(sub),
                    Err(error) => {
                        tracing::warn!(%error, "cannot subscribe to configuration changes")
                    }
                }
            }
            if let Some(sub) = self.subscription.as_mut() {
                if let Ok(Err(error)) = timeout(self.poll_interval, sub.recv()).await {
                    self.subscription = None;
                    tracing::warn!(%error, "configuration subscription interrupted");
                }
            } else if self.started {
                // Also paces a host that keeps rejecting the same snapshot.
                sleep(self.poll_interval).await;
            }
            self.started = true;
            // A message, resync or poll timeout triggers the same authoritative read.
            if let Some(snapshot) = self.sync.store.config_after(applied).await? {
                return Ok(snapshot);
            }
        }
    }
}
