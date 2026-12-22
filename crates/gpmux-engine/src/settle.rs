use crate::ports::{Ledger, UsageRecord};
use gpmux_protocol::Usage;
use std::sync::Arc;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    Completed,
    Failed,
    Cancelled,
}

pub struct Settlement {
    record: Option<UsageRecord>,
    ledger: Arc<dyn Ledger>,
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
