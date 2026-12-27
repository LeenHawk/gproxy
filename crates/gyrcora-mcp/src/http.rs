use bytes::Bytes;
use futures_util::StreamExt;
use gyrcora_client::OutboundClient;
use gyrcora_protocol::transport::{Body, Request};
use http::{HeaderMap, Method, StatusCode};
use url::{Position, Url};

#[derive(Debug, thiserror::Error)]
pub enum HttpError {
    #[error("invalid address")]
    Address,
    #[error("the connection failed")]
    Transport,
    #[error("the answer is too large")]
    Large,
}

pub(crate) struct Response {
    pub status: StatusCode,
    pub headers: HeaderMap,
    pub body: Body,
}

pub(crate) async fn send(
    client: &dyn OutboundClient,
    method: Method,
    address: &str,
    headers: HeaderMap,
    body: Vec<u8>,
) -> Result<Response, HttpError> {
    let url = Url::parse(address).map_err(|_| HttpError::Address)?;
    let request = Request {
        method,
        path: url.path().to_owned(),
        query: url.query().map(str::to_owned),
        headers,
        body: Body::Complete(body.into()),
    };
    let response = client
        .send(&url[..Position::BeforePath], request)
        .await
        .map_err(|_| HttpError::Transport)?;
    Ok(Response {
        status: response.status,
        headers: response.headers,
        body: response.body,
    })
}

/// Hands each chunk to `read` until it returns a value.
pub(crate) async fn chunks<T>(
    body: Body,
    limit: usize,
    mut read: impl FnMut(&Bytes) -> Option<T>,
) -> Result<Option<T>, HttpError> {
    let mut stream = match body {
        Body::Complete(bytes) if bytes.len() > limit => return Err(HttpError::Large),
        Body::Complete(bytes) => return Ok(read(&bytes)),
        Body::Stream(stream) => stream,
    };
    let mut size = 0;
    while let Some(chunk) = stream.next().await {
        let chunk = chunk.map_err(|_| HttpError::Transport)?;
        size += chunk.len();
        if size > limit {
            return Err(HttpError::Large);
        }
        if let Some(found) = read(&chunk) {
            return Ok(Some(found));
        }
    }
    Ok(None)
}

pub(crate) async fn whole(body: Body, limit: usize) -> Result<Vec<u8>, HttpError> {
    let mut whole = Vec::new();
    chunks(body, limit, |chunk| {
        whole.extend_from_slice(chunk);
        None::<()>
    })
    .await?;
    Ok(whole)
}
