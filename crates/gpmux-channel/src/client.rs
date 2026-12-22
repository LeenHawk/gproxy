use gpmux_protocol::{Body, TransportError, WireResponse};
use std::{future::Future, pin::Pin};

pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

pub trait HttpClient: Send + Sync {
    fn send(
        &self,
        request: http::Request<Body>,
    ) -> BoxFuture<'_, Result<WireResponse, TransportError>>;
}
