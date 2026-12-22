use crate::{Auth, BoxFuture, HttpClient, Verdict, standard_verdict};
use bytes::Bytes;
use gpmux_protocol::{
    Body, Dialect, Operation, OperationKey, TransportError, WireRequest, WireResponse,
};
use serde_json::Value;

/// Static facts, also what a management UI builds its forms from.
#[derive(Debug)]
pub struct Descriptor {
    /// Stored in provider rows; never renamed.
    pub id: &'static str,
    pub name: &'static str,
    pub base_url: &'static str,
    pub config: &'static [ConfigKey],
    /// Name of the client identity (TLS, HTTP/2) the upstream expects.
    pub emulation: Option<&'static str>,
}

#[derive(Debug)]
pub struct ConfigKey {
    pub name: &'static str,
    pub help: &'static str,
    pub required: bool,
}

/// One upstream account. No `Debug`: it holds the secret.
#[derive(Clone, Copy)]
pub struct Account<'a> {
    /// The provider's override of `Descriptor::base_url`.
    pub base_url: Option<&'a str>,
    pub config: &'a Value,
    pub secret: &'a Value,
    pub expires_at_ms: Option<i64>,
}

#[derive(Clone, Copy)]
pub struct CallContext<'a> {
    pub account: Account<'a>,
    pub key: OperationKey,
    /// The upstream's name for the model; already in the request.
    pub model: Option<&'a str>,
    /// Stable for one conversation, not the client's raw id.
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

/// Object safe; one shared instance per channel, no state of its own.
pub trait Channel: Send + Sync {
    fn descriptor(&self) -> &'static Descriptor;

    /// Dialects accepted natively, best first. Empty: not supported.
    /// `model` matters for upstreams whose wire depends on it.
    fn dialects(&self, operation: Operation, model: Option<&str>) -> &'static [Dialect];

    /// Address, authenticate and dress the request. Enough for any upstream
    /// that speaks one of our dialects over plain HTTP.
    fn prepare(
        &self,
        context: &CallContext<'_>,
        request: WireRequest,
    ) -> Result<http::Request<Body>, ChannelError>;

    /// The whole exchange. Overridden by private protocols that need several
    /// requests or rebuild a standard response from their own.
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

    /// Asked for every non-2xx response, with its body read.
    fn classify(&self, response: &WireResponse<Bytes>) -> Verdict {
        standard_verdict(response)
    }

    /// `None`: the secret is used as stored and never changes.
    fn auth(&self) -> Option<&dyn Auth> {
        None
    }
}
