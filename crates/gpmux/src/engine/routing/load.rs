//! Load of one credential as seen by this instance.
use std::{
    collections::HashMap,
    sync::{
        Arc, Mutex, PoisonError,
        atomic::{AtomicU64, Ordering::Relaxed},
    },
    time::{Duration, Instant},
};

const LATENCY_WINDOW: Duration = Duration::from_secs(300);

#[derive(Default)]
pub(super) struct Live {
    active: AtomicU64,
    first_token: Mutex<HashMap<Option<String>, Latency>>,
}

struct Latency {
    millis: u64,
    measured: Instant,
}

impl Live {
    pub(super) fn active(&self) -> u64 {
        self.active.load(Relaxed)
    }

    pub(super) fn first_token_millis(&self, model: &Option<String>) -> Option<u64> {
        let latencies = self
            .first_token
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        latencies
            .get(model)
            .filter(|latency| latency.measured.elapsed() < LATENCY_WINDOW)
            .map(|latency| latency.millis)
    }
}

/// One dispatch in progress.
#[must_use = "the dispatch stops counting as active when this is dropped"]
pub struct Flight {
    live: Arc<Live>,
    model: Option<String>,
    slots: Option<u32>,
}

impl Flight {
    pub(super) fn new(live: Arc<Live>, model: Option<String>, slots: Option<u32>) -> Self {
        live.active.fetch_add(1, Relaxed);
        Self { live, model, slots }
    }

    /// The initial dispatch already holds one slot. Shared limits are
    /// enforced separately by admission on each upstream call.
    pub(crate) fn candidate_width(&self) -> u32 {
        let Some(slots) = self.slots else { return 4 };
        let others = self.live.active().saturating_sub(1);
        u64::from(slots).saturating_sub(others).max(1) as u32
    }

    /// Account for another active dispatch on this same credential.
    pub(crate) fn siblings(&self) -> impl Fn() -> Self + Send + Sync + Clone + use<> {
        let live = self.live.clone();
        let model = self.model.clone();
        let slots = self.slots;
        move || Self::new(live.clone(), model.clone(), slots)
    }

    /// Report the time from dispatch to the first token, as a moving average.
    pub fn first_token(&self, elapsed: Duration) {
        let sample = elapsed.as_millis() as u64;
        let measured = Instant::now();
        let mut latencies = self
            .live
            .first_token
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let millis = match latencies.get(&self.model) {
            Some(last) if measured - last.measured < LATENCY_WINDOW => {
                (last.millis * 4 + sample) / 5
            }
            _ => sample,
        };
        latencies.insert(self.model.clone(), Latency { millis, measured });
    }
}

impl Drop for Flight {
    fn drop(&mut self) {
        self.live.active.fetch_sub(1, Relaxed);
    }
}
