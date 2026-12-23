//! Metering is independent of optional, lossy exchange logging. The host
//! owns identities and receives the original record on submission or I/O failure.
use super::Metering;
use crate::{
    metering::{SocketUsage, Usage},
    store::{self, Store, UsageRecord},
};
use std::{num::NonZeroUsize, sync::Arc};
use tokio::{sync::mpsc, task::JoinHandle};

#[derive(Debug)]
pub enum UsageFailure {
    Full,
    Closed,
    Store(store::Error),
}

type Recover = Arc<dyn Fn(UsageRecord, UsageFailure) + Send + Sync>;

#[derive(Clone)]
pub struct UsageWriter {
    sender: mpsc::Sender<UsageRecord>,
    recover: Recover,
}

impl UsageWriter {
    /// Recovery can run from a stream's drop handler and must not block.
    /// Use Store::save_usage directly for settlement that needs a durable receipt.
    pub fn spawn(
        store: Store,
        capacity: NonZeroUsize,
        recover: impl Fn(UsageRecord, UsageFailure) + Send + Sync + 'static,
    ) -> (Self, JoinHandle<()>) {
        let (sender, mut receive) = mpsc::channel(capacity.get());
        let recover: Recover = Arc::new(recover);
        let handle = Self {
            sender,
            recover: recover.clone(),
        };
        let task = tokio::spawn(async move {
            while let Some(record) = receive.recv().await {
                if let Err(error) = store.save_usage(&record).await {
                    recover(record, UsageFailure::Store(error));
                }
            }
        });
        (handle, task)
    }

    pub fn submit(&self, record: UsageRecord) {
        use mpsc::error::TrySendError;
        match self.sender.try_send(record) {
            Ok(()) => {}
            Err(TrySendError::Full(record)) => (self.recover)(record, UsageFailure::Full),
            Err(TrySendError::Closed(record)) => (self.recover)(record, UsageFailure::Closed),
        }
    }

    /// Bind the final report once, including partial streams.
    pub fn http(
        &self,
        limit: usize,
        bind: impl FnOnce(Usage) -> UsageRecord + Send + 'static,
    ) -> Metering {
        let writer = self.clone();
        Metering::new(limit, move |usage| writer.submit(bind(usage)))
    }

    /// Pass the returned callback to meter_socket. Assign a stable ID per unit.
    pub fn socket(
        &self,
        mut bind: impl FnMut(SocketUsage) -> UsageRecord + Send + 'static,
    ) -> impl FnMut(SocketUsage) + Send + 'static {
        let writer = self.clone();
        move |report| writer.submit(bind(report))
    }
}
