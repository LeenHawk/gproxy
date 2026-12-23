//! Native logging has a bounded queue and a single writer per instance.
//! The host drops all senders and awaits the task to flush on shutdown.
use super::{Capture, Captured};
use crate::{
    observability::{CaptureConfig, Encoder, Record, Redactor},
    store::{LogStore, LogWrite},
};
use std::sync::Arc;
use tokio::{
    sync::{OwnedSemaphorePermit, Semaphore, mpsc},
    task::JoinHandle,
};

#[derive(Clone)]
pub struct LogWriter {
    sender: mpsc::Sender<Job>,
    budget: Arc<Semaphore>,
    limit_per_body: usize,
}

struct Job {
    captured: Captured,
    links: Vec<String>,
    _bytes: Option<OwnedSemaphorePermit>,
}

impl LogWriter {
    /// Run on a Tokio runtime. Bound both pending records and retained frame
    /// data. Each open exchange also has an independent limit per direction.
    pub fn spawn(
        store: LogStore,
        records: std::num::NonZeroUsize,
        queue_bytes: u32,
        limit_per_body: usize,
    ) -> (Self, JoinHandle<()>) {
        let (sender, mut receiver) = mpsc::channel::<Job>(records.get());
        let writer = Self {
            sender,
            budget: Arc::new(Semaphore::new(queue_bytes as usize)),
            limit_per_body,
        };
        let task = tokio::spawn(async move {
            while let Some(job) = receiver.recv().await {
                let Job {
                    captured,
                    links,
                    _bytes,
                } = job;
                let Captured {
                    record,
                    bodies,
                    redactor,
                } = captured;
                let bodies = if bodies.is_empty() {
                    Vec::new()
                } else {
                    let scope = record.scope();
                    match tokio::task::spawn_blocking(move || {
                        let encoder = Encoder::new(&scope, redactor);
                        bodies.iter().map(|b| encoder.encode(b)).collect::<Vec<_>>()
                    })
                    .await
                    {
                        Ok(bodies) => bodies,
                        Err(error) => {
                            tracing::warn!(%error,"could not encode log payloads");
                            Vec::new()
                        }
                    }
                };
                let write = LogWrite {
                    record: &record,
                    links: &links,
                    bodies: &bodies,
                };
                if let Err(error) = store.save(write, super::capture::now_ms()).await {
                    tracing::warn!(%error, "could not persist exchange log");
                }
            }
        });
        (writer, task)
    }

    /// Links are IDs of associated records on the opposite side. When the byte
    /// budget is exhausted, queue just metadata and the partial body states.
    pub fn capture(
        &self,
        config: CaptureConfig,
        record: Record,
        links: Vec<String>,
        redactor: Redactor,
    ) -> Option<Capture> {
        let writer = self.clone();
        Capture::start(
            config,
            record,
            redactor,
            self.limit_per_body,
            move |mut captured| {
                let size = captured
                    .bodies
                    .iter()
                    .fold(0usize, |n, body| n.saturating_add(body.retained_bytes()));
                let permit = u32::try_from(size)
                    .ok()
                    .and_then(|size| writer.budget.try_acquire_many_owned(size).ok());
                if permit.is_none() {
                    for body in &mut captured.bodies {
                        body.discard();
                    }
                }
                if writer
                    .sender
                    .try_send(Job {
                        captured,
                        links,
                        _bytes: permit,
                    })
                    .is_err()
                {
                    tracing::warn!("exchange log queue unavailable, dropped record");
                }
            },
        )
    }
}
