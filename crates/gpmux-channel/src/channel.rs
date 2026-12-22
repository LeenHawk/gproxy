use crate::{Auth, BoxFuture, HttpClient, Verdict, standard_verdict};
use bytes::Bytes;
use gpmux_protocol::{
    Body, Dialect, Operation, OperationKey, TransportError, WireRequest, WireResponse,
};
use serde_json::Value;

#[derive(Debug)]
pub struct Descriptor {
    pub id: &'static str,
    pub name: &'static str,
    pub base_url: &'static str,
    pub config: &'static [ConfigKey],
    pub emulation: Option<&'static str>,
}

#[derive(Debug)]
pub struct ConfigKey {
    pub name: &'static str,
    pub help: &'static str,
    pub required: bool,
}

#[derive(Clone, Copy)]
pub struct Account<'a> {
    pub base_url: Option<&'a str>,
    pub config: &'a Value,
    pub secret: &'a Value,
    pub expires_at_ms: Option<i64>,
}

#[derive(Clone, Copy)]
pub struct CallContext<'a> {
    pub account: Account<'a>,
    pub key: OperationKey,
    pub model: Option<&'a str>,
    pub session: Option<&'a str>,
    pub client: &'a dyn HttpClient,
}

#[derive(Debug, thiserror::Error)]
pub enum ChannelError {
    #[error("invalid provider configuration: {0}")]
    Config(String),
    #[error("invalid credential: {0}")]
    Credential(String),
    #[error("the upstream does not support {0:?}")]
    Unsupported(OperationKey),
    #[error("transport: {0}")]
    Transport(#[source] TransportError),
    #[error("unexpected upstream response: {0}")]
    Response(String),
}

pub trait Channel: Send + Sync {
    fn descriptor(&self) -> &'static Descriptor;

    fn dialects(&self, operation: Operation, model: Option<&str>) -> &'static [Dialect];

    fn prepare(
        &self,
        context: &CallContext<'_>,
        request: WireRequest,
    ) -> Result<http::Request<Body>, ChannelError>;

    fn call<'a>(
        &'a self,
        context: &'a CallContext<'a>,
        request: WireRequest,
    ) -> BoxFuture<'a, Result<WireResponse, ChannelError>> {
        Box::pin(async move {
            let request = self.prepare(context, request)?;
            context
                .client
                .send(request)
                .await
                .map_err(ChannelError::Transport)
        })
    }

    fn classify(&self, response: &WireResponse<Bytes>) -> Verdict {
        standard_verdict(response)
    }

    fn auth(&self) -> Option<&dyn Auth> {
        None
    }
}
