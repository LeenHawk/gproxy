//! What a conversion shares with the executor beyond the native messages.
use crate::Applied;
use serde::{Deserialize, Serialize};
use serde_json::Value;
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
    /// Nothing outlives this exchange, so a kept block would be lost.
    unsaved: bool,
    vault: Option<Arc<dyn Vault>>,
}

/// Protects credentials that a client holds until its next turn. Sealed data only opens
/// for the caller, credential, model and operation it was sealed for.
pub trait Vault: Send + Sync {
    /// None if nothing could be sealed. The credential is lost then.
    fn seal(&self, plain: &[u8]) -> Option<Vec<u8>>;
    /// None if the data was altered or sealed for something else.
    fn open(&self, sealed: &[u8]) -> Option<Vec<u8>>;
    fn digest(&self, data: &[u8]) -> [u8; 32];
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Block {
    /// The Responses item that this content belongs to.
    pub item: String,
    /// Native JSON as issued. Only its own mapping interprets it.
    pub content: String,
}

impl Block {
    fn unsigned(&self) -> Self {
        let mut content = self.content.clone();
        if let Ok(mut value) = serde_json::from_str::<Value>(&content) {
            let blocks = match &mut value {
                Value::Array(blocks) => blocks.as_mut_slice(),
                block => std::slice::from_mut(block),
            };
            for block in blocks.iter_mut().filter_map(Value::as_object_mut) {
                block.remove("thoughtSignature");
            }
            content = value.to_string();
        }
        Self {
            item: self.item.clone(),
            content,
        }
    }
}

impl Replay {
    /// Pass only blocks issued by the selected target.
    pub fn new(saved: impl IntoIterator<Item = Block>) -> Self {
        Self {
            saved: saved.into_iter().collect(),
            ..Self::default()
        }
    }

    pub fn unsaved(mut self) -> Self {
        self.unsaved = true;
        self
    }

    /// Forget the signatures of earlier turns, but not the rest of their content.
    pub fn unsigned(mut self) -> Self {
        self.saved = self.saved.iter().map(Block::unsigned).collect();
        self
    }

    pub fn with_vault(mut self, vault: Arc<dyn Vault>) -> Self {
        self.vault = Some(vault);
        self
    }

    pub(crate) fn vault(&self) -> Option<&Arc<dyn Vault>> {
        self.vault.as_ref()
    }

    pub fn find(&self, item: &str) -> Option<&str> {
        let block = self.saved.iter().find(|block| block.item == item)?;
        Some(&block.content)
    }

    /// Return whether a later turn can find the block.
    pub fn keep(&self, item: &str, content: String) -> bool {
        if self.unsaved {
            return false;
        }
        self.kept
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(Block {
                item: item.to_owned(),
                content,
            });
        true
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
