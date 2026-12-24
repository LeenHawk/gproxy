//! What a conversion shares with the executor beyond the native messages.
use crate::Applied;
use serde::{Deserialize, Serialize};
use std::{
    sync::{Arc, Mutex, PoisonError},
    time::Duration,
};
use web_time::{SystemTime, UNIX_EPOCH};

/// Moves into the reply stream, so everything in it is owned.
#[derive(Clone)]
pub struct Turn {
    /// The native model of the selected target.
    pub model: Option<String>,
    /// Maximum bytes of a buffered body, a stream event or accumulated output.
    pub limit: usize,
    pub event_limit: usize,
    pub client_model: Option<String>,
    pub replay: Replay,
    pub applied: Applied,
}

/// Provider content the client's protocol cannot carry, such as signatures.
/// A gateway response ID makes it available to later turns.
#[derive(Clone, Default)]
pub struct Replay {
    saved: Arc<[Block]>,
    kept: Arc<Mutex<Vec<Block>>>,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Block {
    /// The Responses item that this content belongs to.
    pub item: String,
    /// Native JSON as issued. Only its own mapping interprets it.
    pub content: String,
}

impl Replay {
    /// Pass only blocks issued by the selected target.
    pub fn new(saved: impl IntoIterator<Item = Block>) -> Self {
        Self {
            saved: saved.into_iter().collect(),
            kept: Default::default(),
        }
    }

    pub fn find(&self, item: &str) -> Option<&str> {
        let block = self.saved.iter().find(|block| block.item == item)?;
        Some(&block.content)
    }

    pub fn keep(&self, item: &str, content: String) {
        self.kept
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(Block {
                item: item.to_owned(),
                content,
            });
    }

    /// The blocks of this turn's own output.
    pub fn take(&self) -> Vec<Block> {
        std::mem::take(&mut self.kept.lock().unwrap_or_else(PoisonError::into_inner))
    }
}

const GATEWAY: &str = "resp_gw_";

/// An ID the gateway can resolve, unlike the ones issued by an upstream.
pub fn response_id() -> String {
    let now = UNIX_EPOCH.elapsed().unwrap_or_default().as_millis() as u64;
    format!("{GATEWAY}{now:012x}{}", uuid::Uuid::new_v4().simple())
}

/// None for the ID of an upstream.
pub fn issued_at(id: &str) -> Option<SystemTime> {
    let millis = u64::from_str_radix(id.strip_prefix(GATEWAY)?.get(..12)?, 16).ok()?;
    UNIX_EPOCH.checked_add(Duration::from_millis(millis))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StateError {
    Unavailable,
    Conflict,
    /// Never stored, evicted or owned by another caller.
    Missing,
    Expired,
}

impl std::fmt::Display for StateError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Unavailable => "state access failed",
            Self::Conflict => "state changed concurrently",
            Self::Missing => "previous response not found, it may not have completed",
            Self::Expired => "previous response has expired",
        })
    }
}

impl std::error::Error for StateError {}
