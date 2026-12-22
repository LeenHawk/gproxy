use crate::{
    Caller, Provider, Snapshot,
    ports::{ConfigSource, CredentialStore, Ledger, StoreError},
};
use gpmux_channel::{Channel, ChannelError};
use gpmux_protocol::{OperationKey, WireRequest, WireResponse, codec::CodecError};
use std::{collections::HashMap, sync::Arc};
use tokio_util::sync::CancellationToken;

/// The HTTP layer has only recognised the path and read the key.
pub struct Call {
    pub id: String,
    pub caller: Arc<Caller>,
    pub key: OperationKey,
    pub request: WireRequest,
    /// Conversation id found by the HTTP layer; keeps a conversation on one
    /// account and its prompt cache warm.
    pub session: Option<String>,
    pub cancel: CancellationToken,
}

/// Where a call may go, best first. Execution walks it and chooses nothing
/// that is not in it.
#[derive(Debug)]
pub struct Plan {
    pub targets: Vec<Target>,
    pub max_attempts: u32,
}

#[derive(Debug)]
pub struct Target {
    pub provider: Arc<Provider>,
    pub upstream_model: Option<String>,
    /// Ids of enabled credentials, in the order to try them.
    pub credentials: Vec<String>,
}

/// In the client's dialect. The call settles when the body ends or is dropped.
#[derive(Debug)]
pub struct Reply {
    pub response: WireResponse,
}

/// An upstream's refusal is a `Reply`, not an error.
#[derive(Debug, thiserror::Error)]
pub enum EngineError {
    #[error("invalid API key")]
    Unauthenticated,
    #[error("unknown model {0}")]
    UnknownModel(String),
    #[error("model {0} is not allowed for this key")]
    Forbidden(String),
    #[error("no usable credential")]
    NoCredential,
    #[error("cancelled")]
    Cancelled,
    #[error(transparent)]
    Codec(#[from] CodecError),
    #[error(transparent)]
    Channel(#[from] ChannelError),
    #[error(transparent)]
    Store(#[from] StoreError),
}

pub struct Engine {
    pub config: Arc<dyn ConfigSource>,
    pub credentials: Arc<dyn CredentialStore>,
    pub ledger: Arc<dyn Ledger>,
    pub channels: HashMap<&'static str, Arc<dyn Channel>>,
}

impl Engine {
    pub fn admit(&self, _snapshot: &Snapshot, _key: &str) -> Result<Arc<Caller>, EngineError> {
        todo!("step 3")
    }

    /// The only place that chooses. A user-written policy would replace the
    /// ordering in here and nothing else.
    pub fn plan(
        &self,
        _snapshot: &Snapshot,
        _caller: &Caller,
        _model: Option<&str>,
        _session: Option<&str>,
    ) -> Result<Plan, EngineError> {
        todo!("step 3")
    }

    /// plan, adapt, attempt until a target answers, settle.
    pub async fn execute(&self, _call: Call) -> Result<Reply, EngineError> {
        todo!("step 3")
    }
}
