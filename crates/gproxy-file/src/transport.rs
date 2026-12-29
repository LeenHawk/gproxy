use crate::{
    Buffer, Error, ErrorKind, Result,
    opendal::{HttpBody, HttpRedirect, HttpTransport},
};
use futures_util::TryStreamExt;
use http::{Method, Request, Response, StatusCode, Uri};

#[derive(Clone)]
pub(super) struct S3Transport(wreq::Client);

impl std::fmt::Debug for S3Transport {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("S3Transport")
    }
}

impl S3Transport {
    pub(super) fn new() -> Result<Self> {
        // S3 signs requests and serves arbitrary object bytes. A content
        // encoding is object metadata and must survive the transport.
        wreq::Client::builder()
            .no_gzip()
            .no_brotli()
            .no_zstd()
            .no_deflate()
            // A signed request can contain an AWS session token in a
            // non-standard header. Never replay it to a different origin.
            .redirect(wreq::redirect::Policy::custom(|attempt| {
                if attempt.previous.first().is_some_and(|origin| {
                    origin.scheme() != attempt.uri.scheme()
                        || origin.authority() != attempt.uri.authority()
                }) {
                    attempt.stop()
                } else {
                    wreq::redirect::Policy::limited(10).redirect(attempt)
                }
            }))
            .build()
            .map(Self)
            .map_err(network_error)
    }
}

fn network_error(error: wreq::Error) -> Error {
    Error::new(ErrorKind::Unexpected, "S3 HTTP transport failed")
        .with_temporary(error.is_request() || error.is_body() || error.is_decode())
        .set_source(error.without_uri())
}

impl HttpTransport for S3Transport {
    async fn fetch(&self, request: Request<Buffer>) -> Result<Response<HttpBody>> {
        let (mut parts, body) = request.into_parts();
        let head = parts.method == Method::HEAD;
        let mut target = parts.uri.clone();
        if let Some(redirect) = parts.extensions.get::<HttpRedirect>() {
            target = redirect
                .uri()
                .original_uri()
                .parse::<Uri>()
                .map_err(|err| {
                    Error::new(ErrorKind::Unexpected, "invalid S3 redirect URI").set_source(err)
                })?;
            if target.scheme() != parts.uri.scheme() || target.authority() != parts.uri.authority()
            {
                for name in [
                    "authorization",
                    "proxy-authorization",
                    "cookie",
                    "cookie2",
                    "www-authenticate",
                    "x-amz-security-token",
                ] {
                    parts.headers.remove(name);
                }
            }
        }
        let mut builder = self
            .0
            .request(parts.method, target)
            .version(parts.version)
            .headers(parts.headers);
        if !body.is_empty() {
            builder = builder.body(body.to_bytes());
        }
        let mut response = builder.send().await.map_err(network_error)?;
        let size = if head || response.status() == StatusCode::NOT_MODIFIED {
            None
        } else {
            crate::opendal::raw::parse_content_length(response.headers())?
        };
        let mut output = Response::builder()
            .status(response.status())
            .version(response.version());
        if response.uri() != &parts.uri {
            output = output.extension(HttpRedirect::new(response.uri().clone()));
        }
        let headers = std::mem::take(response.headers_mut());
        let stream = response
            .bytes_stream()
            .map_ok(Buffer::from)
            .map_err(network_error);
        let mut output = output
            .extension(parts.uri)
            .body(HttpBody::new(stream, size))
            .expect("valid upstream status and version");
        *output.headers_mut() = headers;
        Ok(output)
    }
}
