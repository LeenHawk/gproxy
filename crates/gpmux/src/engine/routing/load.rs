//! Load of one credential as seen by this instance.
use std::sync::{
    Arc,
    atomic::{AtomicU64, Ordering::Relaxed},
};

#[derive(Default)]
pub(super) struct Live {
    active: AtomicU64,
}

impl Live {
    pub(super) fn active(&self) -> u64 {
        self.active.load(Relaxed)
    }
}

/// One dispatch in progress.
#[must_use = "the dispatch stops counting as active when this is dropped"]
pub struct Flight {
    live: Arc<Live>,
    slots: Option<u32>,
}

impl Flight {
    pub(super) fn new(live: Arc<Live>, slots: Option<u32>) -> Self {
        live.active.fetch_add(1, Relaxed);
        Self { live, slots }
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
        let slots = self.slots;
        move || Self::new(live.clone(), slots)
    }
}

impl Drop for Flight {
    fn drop(&mut self) {
        self.live.active.fetch_sub(1, Relaxed);
    }
}
