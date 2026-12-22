use crate::{
    Caller, Provider, Snapshot,
    ports::{ConfigSource, CredentialStore, HistoryStore, Ledger, StoreError},
};
use gpmux_channel::{Channel, ChannelError};
use gpmux_protocol::{OperationKey, WireRequest, WireResponse, codec::CodecError};
use std::{collections::HashMap, sync::Arc};
use tokio_util::sync::CancellationToken;

pub struct Call {
    pub id: String,
    pub caller: Arc<Caller>,
    pub key: OperationKey,
    pub request: WireRequest,
    pub session: Option<String>,
    pub cancel: CancellationToken,
}

#[derive(Debug)]
pub struct Plan {
    pub targets: Vec<Target>,
    pub max_attempts: u32,
}

#[derive(Debug)]
pub struct Target {
    pub provider: Arc<Provider>,
    pub upstream_model: Option<String>,
    pub credentials: Vec<String>,
}

#[derive(Debug)]
pub struct Reply {
    pub response: WireResponse,
}

#[derive(Debug, thiserror::Error)]
pub enum EngineError {
    #[error("invalid API key")]
    Unauthenticated,
    #[error("unknown model {0}")]
    UnknownModel(String),
    #[error("model {0} is not allowed for this key")]
    Forbidden(String),
    #[error("previous response {0} was not found")]
    UnknownPrevious(String),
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
    pub history: Arc<dyn HistoryStore>,
    pub channels: HashMap<&'static str, Arc<dyn Channel>>,
}

impl Engine {
    pub fn admit(&self, _snapshot: &Snapshot, _key: &str) -> Result<Arc<Caller>, EngineError> {
        todo!()
    }

    pub fn plan(
        &self,
        _snapshot: &Snapshot,
        _caller: &Caller,
        _model: Option<&str>,
        _session: Option<&str>,
    ) -> Result<Plan, EngineError> {
        todo!()
    }

    pub async fn execute(&self, _call: Call) -> Result<Reply, EngineError> {
        todo!()
    }
}
