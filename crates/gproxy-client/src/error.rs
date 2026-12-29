/// Failures before a response head arrives. Later ones stay on the body or
/// socket as a `StreamError`.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("invalid connection configuration: {0}")]
    InvalidConfig(&'static str),
    #[error("failed to parse proxy URL")]
    InvalidProxy(#[source] url::ParseError),
    #[error("no HTTP client is compiled into this build")]
    Unavailable,
    #[cfg(all(feature = "wreq", not(target_arch = "wasm32")))]
    #[error("wreq client construction failed")]
    Wreq(#[source] wreq::Error),
    #[cfg(not(target_arch = "wasm32"))]
    #[error("client construction task failed")]
    BuildTask(#[source] tokio::task::JoinError),
    #[error("unsupported by this client: {0}")]
    Unsupported(&'static str),
    #[error("upstream request failed before a response arrived")]
    Transport(#[source] Box<dyn std::error::Error + Send + Sync>),
    #[cfg(target_arch = "wasm32")]
    #[error("JS host error: {0}")]
    Host(String),
}
