use crate::ports::{Ledger, UsageRecord};
use gpmux_protocol::Usage;
use std::sync::Arc;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    Completed,
    Failed,
    /// The client left. Usage seen up to then still counts.
    Cancelled,
}

/// Opened before the first attempt and moved into the response body. The
/// record starts as `Cancelled`, so dropping this at any point settles the
/// call correctly and no path can skip it.
pub struct Settlement {
    record: Option<UsageRecord>,
    ledger: Arc<dyn Ledger>,
    /// Runs the write after the body is gone.
    spawn: fn(Arc<dyn Ledger>, UsageRecord),
}

impl Settlement {
    pub fn open(
        mut record: UsageRecord,
        ledger: Arc<dyn Ledger>,
        spawn: fn(Arc<dyn Ledger>, UsageRecord),
    ) -> Self {
        record.outcome = Outcome::Cancelled;
        Self {
            record: Some(record),
            ledger,
            spawn,
        }
    }

    /// The facts of the current attempt, filled in as they become known.
    pub fn record(&mut self) -> Option<&mut UsageRecord> {
        self.record.as_mut()
    }

    pub fn finish(mut self, outcome: Outcome, usage: Option<Usage>) {
        if let Some(record) = &mut self.record {
            record.outcome = outcome;
            record.usage = usage;
        }
    }
}

impl Drop for Settlement {
    fn drop(&mut self) {
        if let Some(record) = self.record.take() {
            (self.spawn)(self.ledger.clone(), record);
        }
    }
}
