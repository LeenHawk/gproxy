//! One bounded writer for exchange logs. Usage has its own persistence path.
use super::{Capture, Captured, capture::now_ms};
use crate::{
    observability::{
        BlobData, BodyCapture, CaptureBudget, CaptureConfig, Direction, EncodedBody, Encoder,
        Format, Record, Redactor,
    },
    store::{self, LogStore, LogWrite},
};
use std::{
    num::NonZeroUsize,
    sync::{
        Arc,
        atomic::{AtomicU64, AtomicUsize, Ordering::Relaxed},
    },
};
use tokio::{sync::mpsc, task::JoinHandle};

const BATCH: usize = 32;

#[derive(Clone)]
pub struct LogWriter {
    sender: mpsc::Sender<Job>,
    budget: CaptureBudget,
    limit_per_body: usize,
    stats: Arc<Counters>,
}

#[derive(Default)]
struct Counters {
    open: AtomicUsize,
    saved: AtomicU64,
    partial_bodies: AtomicU64,
    dropped_records: AtomicU64,
    deferred_segments: AtomicU64,
    dropped_turns: AtomicU64,
    encoding_failures: AtomicU64,
    database_failures: AtomicU64,
    object_failures: AtomicU64,
}

/// A local snapshot. Counts are cumulative for the lifetime of this writer.
#[derive(Debug, Clone, Copy, serde::Serialize)]
pub struct WriterStats {
    pub queued: usize,
    pub reserved_bytes: usize,
    pub saved_writes: u64,
    pub partial_bodies: u64,
    pub dropped_records: u64,
    pub deferred_segments: u64,
    pub dropped_turns: u64,
    pub encoding_failures: u64,
    pub database_failures: u64,
    pub object_failures: u64,
}

struct Job {
    captured: Captured,
    links: Arc<[String]>,
}

struct BatchItem {
    record: Record,
    links: Arc<[String]>,
    bodies: Vec<EncodedBody>,
    turns: Vec<Record>,
}

fn encode(jobs: Vec<Job>) -> Vec<BatchItem> {
    jobs.into_iter()
        .map(|job| {
            let Captured {
                record,
                bodies,
                redactor,
                turns,
            } = job.captured;
            let bodies = if bodies.is_empty() {
                Vec::new()
            } else {
                let encoder = Encoder::new(&record.scope(), redactor);
                bodies.iter().map(|b| encoder.encode(b)).collect()
            };
            BatchItem {
                record,
                links: job.links,
                bodies,
                turns,
            }
        })
        .collect()
}

fn batch(items: &[BatchItem]) -> Vec<LogWrite<'_>> {
    let mut writes = Vec::with_capacity(items.len());
    for item in items {
        writes.push(LogWrite {
            record: &item.record,
            links: &item.links,
            bodies: &item.bodies,
        });
        writes.extend(item.turns.iter().map(|record| LogWrite {
            record,
            links: &[],
            bodies: &[],
        }));
    }
    writes
}

impl Counters {
    fn result(&self, result: store::Result<()>, count: u64) {
        match result {
            Ok(()) => {
                self.saved.fetch_add(count, Relaxed);
            }
            Err(error) => {
                let failed = match &error {
                    store::Error::Object(_) | store::Error::ObjectName => &self.object_failures,
                    _ => &self.database_failures,
                };
                failed.fetch_add(count, Relaxed);
                tracing::warn!(%error,"could not persist exchange log");
            }
        }
    }
}

impl LogWriter {
    /// The byte budget covers active captures and queued frames together.
    /// Drop all senders and await the task to drain on shutdown.
    pub fn spawn(
        store: LogStore,
        records: NonZeroUsize,
        queue_bytes: u32,
        limit_per_body: usize,
    ) -> (Self, JoinHandle<()>) {
        let (sender, mut rx) = mpsc::channel::<Job>(records.get());
        let stats = Arc::new(Counters::default());
        let writer = Self {
            sender,
            budget: CaptureBudget::new(queue_bytes as usize),
            limit_per_body,
            stats: stats.clone(),
        };
        let task = tokio::spawn(async move {
            loop {
                let mut jobs = Vec::new();
                let n = rx.recv_many(&mut jobs, BATCH).await;
                if n == 0 {
                    return;
                }
                let mut items = if jobs.iter().any(|j| !j.captured.bodies.is_empty()) {
                    match tokio::task::spawn_blocking(move || encode(jobs)).await {
                        Ok(items) => items,
                        Err(error) => {
                            stats.encoding_failures.fetch_add(n as u64, Relaxed);
                            tracing::warn!(%error,"could not encode log batch");
                            continue;
                        }
                    }
                } else {
                    encode(jobs)
                };
                let now = now_ms();
                let mut writes = batch(&items);
                let mut result = store.save_batch(&writes, now).await;
                if matches!(
                    result,
                    Err(store::Error::Object(_) | store::Error::ObjectName)
                ) {
                    // The upload failed before the transaction. Never upload the
                    // successful objects again while isolating an outage.
                    stats.result(result, 1);
                    drop(writes);
                    let mut omitted = 0;
                    for body in items.iter_mut().flat_map(|item| &mut item.bodies) {
                        if body
                            .blobs()
                            .values()
                            .any(|blob| matches!(blob.data, BlobData::Media(_)))
                        {
                            *body = body.without_content();
                            omitted += 1;
                        }
                    }
                    stats.partial_bodies.fetch_add(omitted, Relaxed);
                    writes = batch(&items);
                    result = store.save_batch(&writes, now).await;
                }
                if writes.len() > 1 && matches!(result, Err(store::Error::Conflict)) {
                    for write in writes {
                        stats.result(store.save(write, now).await, 1);
                    }
                } else {
                    stats.result(result, writes.len() as u64);
                }
            }
        });
        (writer, task)
    }

    pub fn stats(&self) -> WriterStats {
        let s = &self.stats;
        WriterStats {
            queued: (self.sender.max_capacity() - self.sender.capacity())
                .saturating_sub(s.open.load(Relaxed)),
            reserved_bytes: self.budget.used(),
            saved_writes: s.saved.load(Relaxed),
            partial_bodies: s.partial_bodies.load(Relaxed),
            dropped_records: s.dropped_records.load(Relaxed),
            deferred_segments: s.deferred_segments.load(Relaxed),
            dropped_turns: s.dropped_turns.load(Relaxed),
            encoding_failures: s.encoding_failures.load(Relaxed),
            database_failures: s.database_failures.load(Relaxed),
            object_failures: s.object_failures.load(Relaxed),
        }
    }

    pub fn capture(
        &self,
        config: CaptureConfig,
        record: Record,
        links: Vec<String>,
        redactor: Redactor,
    ) -> Option<Capture> {
        if !config.side(record.side).enabled() {
            return None;
        }
        Capture::segmented(
            self.budget.clone(),
            config,
            record,
            redactor,
            self.limit_per_body,
            Delivery {
                terminal: None,
                sender: self.sender.clone(),
                stats: self.stats.clone(),
                links: links.into(),
            },
        )
    }
}

pub(super) struct Delivery {
    terminal: Option<mpsc::OwnedPermit<Job>>,
    sender: mpsc::Sender<Job>,
    stats: Arc<Counters>,
    links: Arc<[String]>,
}

impl Delivery {
    fn job(&self, captured: Captured) -> Job {
        let partial = captured.bodies.iter().filter(|b| b.partial()).count();
        if partial != 0 {
            self.stats.partial_bodies.fetch_add(partial as u64, Relaxed);
        }
        Job {
            captured,
            links: self.links.clone(),
        }
    }

    fn reserve_end(&mut self) -> bool {
        if self.terminal.is_some() {
            return true;
        }
        // Only a stream that is actually publishing a segment needs a final
        // slot. At least half the queue stays available for ordinary writes.
        let Ok(slot) = self.sender.clone().try_reserve_owned() else {
            return false;
        };
        let limit = self.sender.max_capacity() / 2;
        if self
            .stats
            .open
            .try_update(Relaxed, Relaxed, |n| (n < limit).then_some(n + 1))
            .is_err()
        {
            return false;
        }
        self.terminal = Some(slot);
        true
    }

    pub fn progress(&mut self, current: &mut Captured, metadata: bool) {
        let sender = self.sender.clone();
        let slot = sender.try_reserve().ok().filter(|_| self.reserve_end());
        let Some(slot) = slot else {
            self.stats.deferred_segments.fetch_add(1, Relaxed);
            // The frames remain in the live capture under the shared budget.
            if current.turns.len() > BATCH {
                let dropped = current.turns.len() - BATCH;
                current.turns.truncate(BATCH);
                self.stats.dropped_turns.fetch_add(dropped as u64, Relaxed);
            }
            return;
        };
        let bodies = current
            .bodies
            .iter_mut()
            .filter(|b| {
                matches!(b.format, Format::WebSocket)
                    || (b.direction == Direction::Response
                        && matches!(b.format, Format::Sse | Format::JsonLines))
            })
            .filter_map(BodyCapture::take_segment)
            .collect();
        let mut record = current.record.clone();
        if !metadata {
            record = record.without_metadata();
        }
        slot.send(self.job(Captured {
            record,
            bodies,
            turns: std::mem::take(&mut current.turns),
            redactor: current.redactor.clone(),
        }));
    }

    pub fn finish(mut self, captured: Captured) {
        if let Some(slot) = self.terminal.take() {
            slot.send(self.job(captured));
            self.stats.open.fetch_sub(1, Relaxed);
            return;
        }
        if let Err(error) = self.sender.try_send(self.job(captured)) {
            let missed = error.into_inner().captured;
            self.stats.dropped_records.fetch_add(1, Relaxed);
            self.stats
                .dropped_turns
                .fetch_add(missed.turns.len() as u64, Relaxed);
        }
    }
}
