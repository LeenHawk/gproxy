use gpmux_protocol::{Body, TransportError, WireResponse};
use std::{future::Future, pin::Pin};

pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// Already configured for the account: proxy, TLS identity, timeouts. Any
/// status is `Ok`; an error means no response head arrived. Implementations do
/// not retry and do not follow redirects to another origin.
pub trait HttpClient: Send + Sync {
    fn send(
        &self,
        request: http::Request<Body>,
    ) -> BoxFuture<'_, Result<WireResponse, TransportError>>;
}
